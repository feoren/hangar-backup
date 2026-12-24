//! Notices: told once, told once more when it is over, and nothing secret on the way.

use base64::prelude::{Engine as _, BASE64_STANDARD};
use hangar_backup_protocol::admin::ErrorBody;
use hangar_backup_protocol::watch::{NoticeEvent, NoticeSettings};
use hangar_backup_protocol::RunState;
use hangar_backup_server::app::App;
use hangar_backup_server::notices::{Disk, NoticeError};
use hangar_backup_server::store::NewRun;
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::fakes::*;
use common::Server;

const DAY: i64 = 24 * 60 * 60 * 1000;
const PLENTY: Option<Disk> = Some(Disk {
    free: 1 << 40,
    total: 1 << 41,
});

fn settings(channels: Value) -> NoticeSettings {
    serde_json::from_value(json!({
        "channels": channels,
        "events": [
            "backup_failed", "backup_gaps", "backup_overdue", "mass_change", "store_damaged",
            "copy_failed", "disk_low", "trial_failed"
        ],
        "overdue_days": 5, "language": "de"
    }))
    .unwrap()
}

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// The app over these folders, with one webhook.
async fn watched(folders: &Folders, web: &Web) -> std::sync::Arc<App> {
    let app = app(folders).await;
    let hook = json!([{ "type": "webhook", "url": web.url("/hook?k=1") }]);
    app.notices.save(settings(hook)).await.unwrap();
    app
}

/// What the webhook got in one round.
async fn round(app: &App, web: &Web, disk: Option<Disk>, now: i64) -> Vec<(String, bool)> {
    app.notices.look(disk, now).await.unwrap();
    app.notices.deliver(&app.outgoing, now).await.unwrap();
    let got = web.take().into_iter();
    got.map(|got| {
        let event = got.body["event"].as_str().unwrap().to_owned();
        (event, got.body["over"].as_bool().unwrap())
    })
    .collect()
}

fn told(event: &str, over: bool) -> Vec<(String, bool)> {
    vec![(event.to_owned(), over)]
}

async fn run(app: &App, job: NewRun, state: RunState) {
    if state.has_snapshot() {
        let run = start(&app.store, job).await;
        app.store.put_page(run, 0, home()).await.unwrap();
        app.store.finish_run(run, end(state, 1)).await.unwrap();
    } else {
        let run = start(&app.store, job).await;
        app.store.finish_run(run, end(state, 0)).await.unwrap();
    }
}

/// Gives the job a backup every night, as if it had been set at `since`.
async fn schedule(app: &App, job: NewRun, since: i64) {
    let nightly =
        json!([{ "kind": "incremental", "weekdays": [0, 1, 2, 3, 4, 5, 6], "minute": 60 }]);
    schedule_as(app, job, since, nightly).await;
}

async fn schedule_as(app: &App, job: NewRun, since: i64, schedules: Value) {
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.schedules', json(?), '$.enabled', json('true')),
           scheduled_ms = ? WHERE id = ?",
    )
    .bind(schedules.to_string())
    .bind(since)
    .bind(job.job)
    .execute(&app.store.pool())
    .await
    .unwrap();
}

#[tokio::test]
async fn the_same_trouble_is_told_once_and_its_end_once() {
    let folders = Folders::new("notices");
    let web = Web::start().await;
    let first = watched(&folders, &web).await;
    let job = add_job(&first.store, 1).await;
    let now = now_ms();
    assert!(round(&first, &web, PLENTY, now).await.is_empty());

    run(&first, job, RunState::Failed).await;
    assert_eq!(
        round(&first, &web, PLENTY, now).await,
        told("backup_failed", false)
    );
    run(&first, job, RunState::Failed).await;
    assert!(round(&first, &web, PLENTY, now).await.is_empty());
    // A cancelled one says nothing.
    run(&first, job, RunState::Cancelled).await;
    assert!(round(&first, &web, PLENTY, now).await.is_empty());
    let app = std::sync::Arc::into_inner(first).unwrap();
    app.store.close().await;

    let app = self::app(&folders).await;
    assert!(
        round(&app, &web, PLENTY, now).await.is_empty(),
        "after a restart"
    );
    run(&app, job, RunState::Warnings).await;
    let both = [told("backup_failed", true), told("backup_gaps", false)].concat();
    assert_eq!(round(&app, &web, PLENTY, now).await, both);
    // A failed one says nothing about the files that could not be read.
    let now = now + DAY / 3;
    run(&app, job, RunState::Failed).await;
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("backup_failed", false)
    );
    run(&app, job, RunState::Succeeded).await;
    let both = [told("backup_failed", true), told("backup_gaps", true)].concat();
    assert_eq!(round(&app, &web, PLENTY, now).await, both);

    let full = Some(Disk {
        free: 1 << 30,
        total: 1 << 41,
    });
    assert_eq!(round(&app, &web, full, now).await, told("disk_low", false));
    assert!(round(&app, &web, None, now).await.is_empty());
    assert_eq!(round(&app, &web, PLENTY, now).await, told("disk_low", true));

    // Whoever does not want to hear of it does not, and hears of it later when it is still so.
    let mut fewer = app.notices.settings().await.unwrap();
    fewer.events = vec![NoticeEvent::DiskLow];
    app.notices.save(fewer.clone()).await.unwrap();
    run(&app, job, RunState::Failed).await;
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    fewer.events.push(NoticeEvent::BackupFailed);
    app.notices.save(fewer).await.unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("backup_failed", false)
    );
}

#[tokio::test]
async fn a_job_without_a_backup_for_days_is_overdue() {
    let folders = Folders::new("notices-overdue");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let now = now_ms();
    let later = now + 30 * DAY;
    // Only by hand: never overdue.
    assert!(round(&app, &web, PLENTY, later).await.is_empty());
    schedule(&app, job, now).await;
    assert!(round(&app, &web, PLENTY, now + 5 * DAY).await.is_empty());
    // It never had one.
    let day = now + 5 * DAY + 60_000;
    assert_eq!(
        round(&app, &web, PLENTY, day).await,
        told("backup_overdue", false)
    );
    assert!(round(&app, &web, PLENTY, day).await.is_empty());
    run(&app, job, RunState::Succeeded).await;
    sqlx::query("UPDATE runs SET started_ms = ?")
        .bind(day + 1000)
        .execute(&app.store.pool())
        .await
        .unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, day + 2000).await,
        told("backup_overdue", true)
    );

    let much_later = day + 20 * DAY;
    assert_eq!(
        round(&app, &web, PLENTY, much_later).await,
        told("backup_overdue", false)
    );
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.enabled', json('false'))")
        .execute(&app.store.pool())
        .await
        .unwrap();
    assert!(
        round(&app, &web, PLENTY, much_later).await.is_empty(),
        "switched off, not over"
    );
}

/// Moving the plan of a job starts the count anew: nothing was due under the new one yet.
#[tokio::test]
async fn a_changed_plan_is_not_overdue_at_once() {
    let folders = Folders::new("notices-changed-plan");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let weekly = json!([{ "kind": "full", "weekdays": [2], "minute": 60 }]);
    let now = now_ms();
    schedule_as(&app, job, now - 7 * DAY, weekly).await;
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    let text: String = sqlx::query_scalar("SELECT settings FROM jobs WHERE id = ?")
        .bind(job.job)
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    let mut settings: hangar_backup_protocol::JobSettings = serde_json::from_str(&text).unwrap();
    settings.schedules[0].weekdays = (0..7).collect();
    app.jobs.change(job.job, &settings).await.unwrap();
    let changed = now_ms();
    assert!(round(&app, &web, PLENTY, changed).await.is_empty());
    assert!(round(&app, &web, PLENTY, now + 5 * DAY).await.is_empty());
    // Another name is no other plan.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    settings.name = "other".into();
    app.jobs.change(job.job, &settings).await.unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, changed + 5 * DAY + 1).await,
        told("backup_overdue", false)
    );
}

/// The number in the notice is the one that counted, not always the one from the settings.
#[tokio::test]
async fn an_overdue_notice_names_the_days_that_count_for_the_job() {
    let folders = Folders::new("notices-overdue-days");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let now = now_ms();
    for (weekdays, days) in [(json!([2]), 8), (json!([0, 1, 2, 3, 4, 5, 6]), 5)] {
        let plan = json!([{ "kind": "full", "weekdays": weekdays, "minute": 60 }]);
        schedule_as(&app, job, now, plan).await;
        app.notices.look(PLENTY, now).await.unwrap();
        let late = now + days * DAY + 60_000;
        app.notices.look(PLENTY, late).await.unwrap();
        app.notices.deliver(&app.outgoing, late).await.unwrap();
        let body = web.take().remove(0).body;
        let expected = format!("Seit mehr als {days} Tagen gibt es kein gutes Backup");
        for part in ["title", "text"] {
            let text = body[part].as_str().unwrap();
            assert!(text.starts_with(&expected), "{text}");
            assert!(!text.contains("{days}"), "{text}");
        }
    }
}

/// A plan with longer breaks than the setting allows is given its longest break and a day.
#[tokio::test]
async fn overdue_waits_for_the_plan_of_the_job() {
    let folders = Folders::new("notices-plans");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let plan = |kind: &str, weekdays: &[u8], minute: u16| json!({ "kind": kind, "weekdays": weekdays, "minute": minute });
    let twelve_hours = DAY / 2;
    for (name, schedules, allowed) in [
        (
            "daily",
            json!([plan("incremental", &[0, 1, 2, 3, 4, 5, 6], 60)]),
            Some(5 * DAY),
        ),
        ("weekly", json!([plan("full", &[2], 60)]), Some(8 * DAY)),
        (
            "Monday and Tuesday",
            json!([plan("incremental", &[1, 0], 60)]),
            Some(7 * DAY),
        ),
        (
            "Monday, Wednesday and Friday",
            json!([plan("incremental", &[0, 2, 4], 60)]),
            Some(5 * DAY),
        ),
        (
            "two plans, from Sunday noon to Saturday midnight",
            json!([plan("full", &[6], 720), plan("incremental", &[5], 0)]),
            Some(5 * DAY + twelve_hours + DAY),
        ),
        ("none", json!([]), None),
    ] {
        // Set anew each time, so the one before is over without a word.
        let now = now_ms();
        schedule_as(&app, job, now, schedules).await;
        let last = now + allowed.unwrap_or(90 * DAY);
        assert!(round(&app, &web, PLENTY, last).await.is_empty(), "{name}");
        if allowed.is_some() {
            let told_late = round(&app, &web, PLENTY, last + 1).await;
            assert_eq!(told_late, told("backup_overdue", false), "{name}");
        }
    }
}

/// A device can end its runs one way and the other all day long.
#[tokio::test]
async fn a_job_that_goes_back_and_forth_is_told_every_six_hours() {
    const HOUR: i64 = DAY / 24;
    let folders = Folders::new("notices-flood");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let other = add_job(&app.store, 2).await;
    let begin = now_ms();
    let mut got = Vec::new();
    for minute in 0..60 {
        for state in [RunState::Failed, RunState::Succeeded] {
            run(&app, job, state).await;
            got.extend(round(&app, &web, PLENTY, begin + minute * 60_000).await);
        }
    }
    let both = [told("backup_failed", false), told("backup_failed", true)].concat();
    assert_eq!(got, both, "its end is told at once");
    run(&app, job, RunState::Failed).await;
    let at = |hours: i64| begin + hours * HOUR;
    assert!(round(&app, &web, PLENTY, at(2)).await.is_empty());
    // Another job is not held back.
    run(&app, other, RunState::Failed).await;
    let failed = told("backup_failed", false);
    assert_eq!(round(&app, &web, PLENTY, at(3)).await, failed);
    // Still so when the time is over: told late, and its end too.
    assert_eq!(round(&app, &web, PLENTY, at(6)).await, failed);
    run(&app, job, RunState::Succeeded).await;
    let over = told("backup_failed", true);
    assert_eq!(round(&app, &web, PLENTY, at(6)).await, over);
}

#[tokio::test]
async fn a_webhook_cannot_be_made_to_call_or_link_anything() {
    let folders = Folders::new("notices-escape");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let name = "<!channel> & <https://example.org|open> @all [a](https://example.org)";
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.name', ?)")
        .bind(name)
        .execute(&app.store.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE devices SET name = ?")
        .bind(name)
        .execute(&app.store.pool())
        .await
        .unwrap();
    run(&app, job, RunState::Failed).await;
    app.notices.look(PLENTY, now_ms()).await.unwrap();
    app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
    let body = web.take().remove(0).body;
    assert_eq!(
        (&body["device_name"], &body["job_name"]),
        (&json!(name), &json!(name))
    );
    let text = body["text"].as_str().unwrap();
    assert!(!text.contains(['<', '>']), "{text}");
    for call in ["@all", "](", "]:"] {
        assert!(!text.contains(call), "{text}");
    }
    let escaped = "&lt;!channel&gt; &amp; &lt;https://example.org|open&gt; \
                   @\u{200b}all [\u{200b}a]\u{200b}(https://example.org)";
    assert_eq!(text.matches(escaped).count(), 2, "{text}");
}

/// What the other parts of the server find: an alarm, damage, and a copy that does not go on.
#[tokio::test]
async fn trouble_with_the_store_and_its_copy_is_told() {
    let folders = Folders::new("notices-store");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let snapshot = back_up(&app.store, job, &[b"one"]).await;
    let now = now_ms();
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    sqlx::query(
        "INSERT INTO alarms (run_id, changed, removed, total, raised_ms) VALUES (?, 90, 10, 100, 0)",
    )
    .bind(snapshot)
    .execute(&app.store.pool())
    .await
    .unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("mass_change", false)
    );
    app.store.dismiss_alarm(snapshot).await.unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("mass_change", true)
    );

    let chunk = folders.files("chunks").remove(0);
    let sound = std::fs::read(&chunk).unwrap();
    std::fs::remove_file(&chunk).unwrap();
    app.check.start(now).await.unwrap();
    app.check.round(app.around()).await.unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("store_damaged", false)
    );
    std::fs::write(&chunk, sound).unwrap();
    app.check.recheck(app.around(), true).await.unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("store_damaged", true)
    );

    // A bucket that does not answer: a short break is no trouble yet.
    let target = json!({
        "target": {
            "type": "s3", "endpoint": "http://127.0.0.1:1", "region": "home", "bucket": "backups",
            "prefix": "", "access_key": "a", "secret_key": "b"
        },
        "keep_deleted_days": 30
    });
    let target = serde_json::from_value(target).unwrap();
    app.copy.save(target).await.unwrap();
    let stopping = app.around().stopping;
    let copying = app.copy.round(&app.store, &app.outgoing, stopping);
    copying.await.unwrap();
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    let later = now + 2 * 60 * 60 * 1000;
    assert_eq!(
        round(&app, &web, PLENTY, later).await,
        told("copy_failed", false)
    );
    assert!(round(&app, &web, PLENTY, later).await.is_empty());
}

/// The admin has seen one alarm, and the next one comes before anybody looks again.
#[tokio::test]
async fn an_alarm_right_after_the_last_one_is_told_too() {
    let folders = Folders::new("notices-next-alarm");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let mut ids = Vec::new();
    for content in [b"1", b"2", b"3"] {
        ids.push(back_up(&app.store, job, &[content]).await);
    }
    let raise = async |run: i64| {
        sqlx::query(
            "INSERT INTO alarms (run_id, changed, removed, total, raised_ms)
             VALUES (?, 90, 10, 100, 0)",
        )
        .bind(run)
        .execute(&app.store.pool())
        .await
        .unwrap();
    };
    let now = now_ms();
    raise(ids[1]).await;
    let begins = told("mass_change", false);
    assert_eq!(round(&app, &web, PLENTY, now).await, begins);
    app.store.dismiss_alarm(ids[1]).await.unwrap();
    raise(ids[2]).await;
    assert_eq!(round(&app, &web, PLENTY, now).await, begins);
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    // One of an earlier backup, whose comparison had to wait.
    raise(ids[0]).await;
    assert_eq!(round(&app, &web, PLENTY, now).await, begins);
    app.store.dismiss_alarm(ids[2]).await.unwrap();
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    app.store.dismiss_alarm(ids[0]).await.unwrap();
    assert_eq!(
        round(&app, &web, PLENTY, now).await,
        told("mass_change", true)
    );
}

#[tokio::test]
async fn what_a_channel_does_not_take_waits_in_order() {
    let folders = Folders::new("notices-retry");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let now = now_ms();
    web.answer(500);
    run(&app, job, RunState::Failed).await;
    assert_eq!(round(&app, &web, PLENTY, now).await.len(), 1);
    run(&app, job, RunState::Succeeded).await;
    assert!(
        round(&app, &web, PLENTY, now + 1000).await.is_empty(),
        "not so soon again"
    );
    web.answer(302);
    let again = round(&app, &web, PLENTY, now + 61_000).await;
    assert_eq!(
        again,
        told("backup_failed", false),
        "the redirect is not followed"
    );
    web.answer(200);
    let both = [told("backup_failed", false), told("backup_failed", true)].concat();
    assert_eq!(round(&app, &web, PLENTY, now + 10 * 60_000).await, both);
    assert!(round(&app, &web, PLENTY, now + DAY).await.is_empty());
}

#[tokio::test]
async fn a_notice_names_the_computer_and_the_job_in_the_language_of_the_admin() {
    let folders = Folders::new("notices-text");
    let web = Web::start().await;
    let app = app(&folders).await;
    let ntfy = json!([
        { "type": "ntfy", "url": web.url("/"), "topic": "backup", "token": "tk_1" },
        { "type": "webhook", "url": web.url("/hook") }
    ]);
    app.notices.save(settings(ntfy)).await.unwrap();
    let job = add_job(&app.store, 1).await;
    run(&app, job, RunState::Failed).await;
    let now = now_ms();
    app.notices.look(PLENTY, now).await.unwrap();
    app.notices.deliver(&app.outgoing, now).await.unwrap();
    let mut got = web.take();
    got.sort_by_key(|got| got.path.clone());
    let device = sqlx::query_scalar::<_, String>("SELECT name FROM devices")
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    let ntfy = &got[0];
    assert_eq!(ntfy.authorization.as_deref(), Some("Bearer tk_1"));
    assert_eq!(ntfy.body["topic"], "backup");
    let title = ntfy.body["title"].as_str().unwrap();
    assert!(
        title.starts_with("Ein Backup ist fehlgeschlagen: "),
        "{title}"
    );
    assert!(title.ends_with(&format!("({device})")), "{title}");
    let hook = &got[1];
    assert_eq!((&hook.path[..], &hook.authorization), ("/hook", &None));
    assert_eq!(hook.body["device_name"], device);
    assert_eq!(hook.body["at"], now / 1000);
    assert_eq!(hook.body["title"], title);
}

fn mail(host: &str, port: u16, security: &str) -> Value {
    json!({
        "type": "mail", "host": host, "port": port, "security": security, "user": "nas",
        "password": "geheim", "from": "nas@example.org", "to": ["me@example.org", "you@example.org"]
    })
}

#[tokio::test]
async fn a_mail_goes_out_encrypted_or_not_at_all() {
    let folders = Folders::new("notices-mail");
    let mut app = std::sync::Arc::into_inner(app(&folders).await).unwrap();
    let certificate = Certificate::new();
    app.outgoing = certificate.trusted();
    let test = async |port, security| {
        let settings = settings(json!([mail("localhost", port, security)]));
        let tested = app.notices.test(&app.outgoing, settings, 880_106_106_000);
        tested.await.unwrap().errors.remove(0)
    };
    for (kind, security) in [(MailServer::Tls, "tls"), (MailServer::StartTls, "starttls")] {
        let (port, running) = mail_server(kind, &certificate).await;
        assert_eq!(test(port, security).await, None);
        let lines = running.await.unwrap();
        let has = |line: &str| lines.iter().any(|own| own == line);
        let sign_in = format!("AUTH PLAIN {}", BASE64_STANDARD.encode("\0nas\0geheim"));
        assert!(has(&sign_in) && has("MAIL FROM:<nas@example.org>"));
        assert!(has("RCPT TO:<me@example.org>") && has("RCPT TO:<you@example.org>"));
        assert!(has("Date: Fri, 21 Nov 1997 09:55:06 +0000"));
        if let Some(at) = lines.iter().position(|line| line == "-- encrypted --") {
            assert_eq!(lines[at - 1], "STARTTLS");
            assert_eq!(at, 2, "nothing but the greeting goes out readable");
        }
        let body = lines.iter().position(String::is_empty).unwrap();
        let end = lines.iter().position(|line| line == ".").unwrap();
        let text = BASE64_STANDARD
            .decode(lines[body + 1..end].concat())
            .unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("Hangar-Backup-Servers"), "{text}");
    }

    let (port, running) = mail_server(MailServer::Plain, &certificate).await;
    let error = test(port, "starttls").await.unwrap();
    assert!(error.contains("STARTTLS"), "{error}");
    assert_eq!(
        running.await.unwrap().len(),
        1,
        "nothing after the greeting"
    );

    let (port, running) = mail_server(MailServer::Refusing, &certificate).await;
    let error = test(port, "tls").await.unwrap();
    assert!(error.contains("535 5.7.8"), "{error}");
    let secret = BASE64_STANDARD.encode("\0nas\0geheim");
    assert!(
        !error.contains("geheim") && !error.contains(&secret),
        "{error}"
    );
    running.await.unwrap();

    let stranger = Certificate::new();
    let (port, _running) = mail_server(MailServer::Tls, &stranger).await;
    let error = test(port, "tls").await.unwrap();
    assert!(error.contains("certificate"), "{error}");
}

/// One address that is gone must not silence the others.
#[tokio::test]
async fn a_refused_recipient_keeps_no_mail_from_the_others() {
    let folders = Folders::new("notices-recipients");
    let certificate = Certificate::new();
    let mut app = std::sync::Arc::into_inner(app(&folders).await).unwrap();
    app.outgoing = certificate.trusted();
    let job = add_job(&app.store, 1).await;
    let (port, running) = mail_server(MailServer::Picky, &certificate).await;
    let picky = settings(json!([mail("localhost", port, "tls")]));
    app.notices.save(picky.clone()).await.unwrap();
    run(&app, job, RunState::Failed).await;
    let now = now_ms();
    app.notices.look(PLENTY, now).await.unwrap();
    app.notices.deliver(&app.outgoing, now).await.unwrap();
    let lines = running.await.unwrap();
    let asked = lines.iter().filter(|line| line.starts_with("RCPT")).count();
    let mails = lines.iter().filter(|line| *line == "DATA").count();
    assert_eq!((asked, mails), (2, 1), "{lines:?}");
    assert_eq!(in_outbox(&app).await, 0);

    // The admin who tries it out hears whom it does not reach.
    let (port, running) = mail_server(MailServer::Picky, &certificate).await;
    let mut settings = picky;
    settings.channels = self::settings(json!([mail("localhost", port, "tls")])).channels;
    let tried = app.notices.test(&app.outgoing, settings.clone(), now).await;
    let error = tried.unwrap().errors[0].clone().unwrap();
    assert!(error.contains("you@example.org") && error.contains("no such mailbox"));
    assert!(!error.contains("me@example.org"), "{error}");
    let lines = running.await.unwrap();
    assert!(lines.contains(&"DATA".to_owned()));

    // Without anybody who takes it, it waits.
    let (port, running) = mail_server(MailServer::Closed, &certificate).await;
    settings.channels = self::settings(json!([mail("localhost", port, "tls")])).channels;
    app.notices.save(settings).await.unwrap();
    run(&app, job, RunState::Succeeded).await;
    app.notices.look(PLENTY, now).await.unwrap();
    app.notices.deliver(&app.outgoing, now).await.unwrap();
    let lines = running.await.unwrap();
    assert!(!lines.contains(&"DATA".to_owned()));
    let waiting: Vec<(String, bool)> =
        sqlx::query_as("SELECT event, former IS NOT NULL FROM notice_outbox ORDER BY id")
            .fetch_all(&app.store.pool())
            .await
            .unwrap();
    // The first is the last word to the server of before, which is gone.
    let expected = [("notices_changed", true), ("backup_failed", false)];
    assert_eq!(
        waiting,
        expected.map(|(event, former)| (event.to_owned(), former))
    );
}

async fn in_outbox(app: &App) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM notice_outbox")
        .fetch_one(&app.store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn secrets_stay_on_the_server_and_go_nowhere_else() {
    let server = Server::start("notices-secrets").await;
    let cookie = server.set_up().await;
    let put = |channels: Value| {
        let mut body = serde_json::to_value(settings(channels)).unwrap();
        body["password"] = json!(common::PASSWORD);
        server.web("PUT", "/notices", &cookie, body)
    };
    let hook = "https://hooks.example.org/services/T0/verysecretword";
    let mut own = mail("mail.example.org", 465, "tls");
    let channels = json!([
        own, { "type": "webhook", "url": hook },
        { "type": "ntfy", "url": "https://ntfy.sh", "topic": "x", "token": "tk_secret" }
    ]);
    assert_eq!(put(channels).await.status, 204);
    let shown = server.web("GET", "/notices", &cookie, Value::Null).await;
    let text = shown.body.to_string();
    for secret in ["geheim", "very", "tk_secret"] {
        assert!(!text.contains(secret), "{text}");
    }
    let channels = shown.body["channels"].clone();
    assert_eq!(put(channels.clone()).await.status, 204);
    let again = server.web("GET", "/notices", &cookie, Value::Null).await;
    assert_eq!(again.body, shown.body);

    own["password"] = "********".into();
    own["host"] = "evil.example.org".into();
    let refused = put(json!([own])).await;
    assert_eq!((refused.status, refused.code()), (422, "notices"));
    let elsewhere = json!([
        { "type": "ntfy", "url": "https://evil.example.org", "topic": "x", "token": "********" }
    ]);
    assert_eq!(put(elsewhere).await.code(), "notices");
    let _: ErrorBody = serde_json::from_value(refused.body).unwrap();

    server.stop().await;
    let data = common::folder_of("notices-secrets").join("data");
    let database = std::fs::read(data.join("hangar-backup.db")).unwrap();
    let found = |text: &[u8]| database.windows(text.len()).any(|part| part == text);
    assert!(!found(b"geheim") && !found(b"verysecret") && !found(b"example.org"));
}

#[tokio::test]
async fn invalid_settings_are_refused() {
    let folders = Folders::new("notices-invalid");
    let app = app(&folders).await;
    let with = |change: fn(&mut Value)| {
        let mut channel = mail("mail.example.org", 465, "tls");
        change(&mut channel);
        settings(json!([channel]))
    };
    let ntfy = |url: &str, topic: &str| {
        let ntfy = json!([{ "type": "ntfy", "url": url, "topic": topic, "token": null }]);
        settings(ntfy)
    };
    let mut days = settings(json!([]));
    days.overdue_days = 91;
    let mut language = settings(json!([]));
    language.language = "xx".into();
    for (index, wrong) in [
        with(|mail| mail["host"] = "a b".into()),
        with(|mail| mail["port"] = 0.into()),
        with(|mail| mail["from"] = "x\r\ny@z".into()),
        with(|mail| mail["to"] = json!([])),
        with(|mail| mail["to"] = json!(["me@example.org>\r\nDATA"])),
        with(|mail| mail["password"] = Value::Null),
        with(|mail| mail["password"] = "********".into()),
        with(|mail| mail["user"] = "a\0b".into()),
        ntfy("ftp://ntfy.sh", "x"),
        ntfy("https://ntfy.sh/?auth=secret", "x"),
        ntfy("https://ntfy.sh", "a/b"),
        ntfy("https://ntfy.sh", ""),
        days,
        language,
    ]
    .into_iter()
    .enumerate()
    {
        let refused = app.notices.save(wrong).await;
        assert!(matches!(refused, Err(NoticeError::Settings(_))), "{index}");
    }
}

#[tokio::test]
async fn unencrypted_only_inside_the_own_network() {
    let folders = Folders::new("notices-plain");
    let app = app(&folders).await;
    let hooks = json!([
        { "type": "webhook", "url": "http://192.0.2.1/" },
        { "type": "webhook", "url": "http://169.254.169.254/latest" }
    ]);
    let tested = app.notices.test(&app.outgoing, settings(hooks), 0);
    let errors = tested.await.unwrap().errors;
    assert!(errors[0].as_ref().unwrap().contains("own network"));
    assert!(errors[1].as_ref().unwrap().contains("not allowed"));
}

/// Only the program after the backup failed, or a file changed while it was read.
#[tokio::test]
async fn a_warning_without_a_gap_is_told_in_other_words() {
    let folders = Folders::new("notice-whole");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let warnings = async |skipped: u64| {
        let run = start(&app.store, job).await;
        app.store.put_page(run, 0, home()).await.unwrap();
        let mut end = end(RunState::Warnings, 1);
        end.stats.files_skipped = skipped;
        app.store.finish_run(run, end).await.unwrap();
        let now = now_ms();
        app.notices.look(PLENTY, now).await.unwrap();
        app.notices.deliver(&app.outgoing, now).await.unwrap();
        let got = web.take();
        assert!(got.len() < 2);
        got.first().map(|got| {
            assert_eq!(
                (&got.body["event"], &got.body["over"]),
                (&json!("backup_gaps"), &json!(false))
            );
            got.body.to_string()
        })
    };
    let whole = warnings(0).await.unwrap();
    assert!(whole.contains("Alle Dateien sind im Backup"), "{whole}");
    assert_eq!(warnings(0).await, None, "told once");
    // Now files are missing, which was not told so far.
    let gaps = warnings(2).await.unwrap();
    assert!(!gaps.contains("Alle Dateien sind im Backup"), "{gaps}");
    assert_eq!(warnings(1).await, None);
    assert_eq!(warnings(0).await, None);
    close(app).await;
}

/// A drive may lie in a drawer for months: only what the schedules say can be overdue.
#[tokio::test]
async fn a_job_that_only_waits_for_a_drive_is_never_overdue() {
    let folders = Folders::new("notice-drive");
    let web = Web::start().await;
    let app = watched(&folders, &web).await;
    let job = add_job(&app.store, 1).await;
    let now = now_ms();
    schedule_as(&app, job, now, json!([])).await;
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.on_connect',
           json('{\"volume\":\"7a1b\",\"every_hours\":24}'))",
    )
    .execute(&app.store.pool())
    .await
    .unwrap();
    assert!(round(&app, &web, PLENTY, now + 90 * DAY).await.is_empty());
    schedule(&app, job, now).await;
    let late = round(&app, &web, PLENTY, now + 90 * DAY).await;
    assert_eq!(late, told("backup_overdue", false));
    close(app).await;
}

/// Whoever has the session and the password of the admin for a moment cannot make a code in silence,
/// and nobody uses one unheard.
#[tokio::test]
async fn a_rescue_code_and_its_use_are_told_once_with_the_name_of_the_computer() {
    for (event, column) in [
        (NoticeEvent::RescueCode, "rescue_told"),
        (NoticeEvent::RescueUsed, "stick_told"),
    ] {
        is_told_once(event, column).await;
    }
}

async fn is_told_once(event: NoticeEvent, column: &str) {
    let name = serde_json::to_value(event).unwrap();
    let name = name.as_str().unwrap();
    let folders = Folders::new(&format!("notices-{column}"));
    let web = Web::start().await;
    let app = app(&folders).await;
    let hook = |path: &str| json!([{ "type": "webhook", "url": web.url(path) }]);
    let only = |channels: Value| {
        let mut settings = settings(channels);
        settings.events = vec![event];
        settings
    };
    app.notices.save(only(hook("/one"))).await.unwrap();
    add_job(&app.store, 1).await;
    let pool = app.store.pool();
    // The state a code leaves behind; the routes have their own tests.
    let made = async || {
        let made = format!("UPDATE devices SET {column} = 0, name = 'Laptop'");
        sqlx::query(sqlx::AssertSqlSafe(made))
            .execute(&pool)
            .await
            .unwrap();
    };
    let now = now_ms();
    assert!(round(&app, &web, PLENTY, now).await.is_empty());
    made().await;
    app.notices.look(PLENTY, now).await.unwrap();
    app.notices.deliver(&app.outgoing, now).await.unwrap();
    let got = web.take();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body["event"], name);
    assert_eq!(got[0].body["over"], false);
    assert!(
        got[0].body.to_string().contains("Laptop"),
        "{}",
        got[0].body
    );
    assert!(round(&app, &web, PLENTY, now).await.is_empty(), "no end");
    made().await;
    let again = round(&app, &web, PLENTY, now).await;
    assert_eq!(again, told(name, false), "right after the first");

    // A channel that goes before anybody looked still hears of it.
    made().await;
    app.notices.save(only(hook("/two"))).await.unwrap();
    app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
    let got = web.take();
    let events: Vec<_> = got
        .iter()
        .map(|got| (got.path.as_str(), got.body["event"].as_str().unwrap()))
        .collect();
    assert_eq!(events, [("/one", name), ("/one", "notices_changed")]);
    assert!(
        got[0].body.to_string().contains("Laptop"),
        "{}",
        got[0].body
    );
    let after = round(&app, &web, PLENTY, now_ms()).await;
    assert_eq!(after, told(name, false));
    drop(pool);
    close(app).await;
}
