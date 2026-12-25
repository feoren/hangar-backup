//! Silent gaps: a folder that is suddenly empty and a job that finds nothing new, without a false
//! alarm.

use hangar_backup_protocol::watch::{Concern, ConcernKind};
use hangar_backup_protocol::{compare_paths, Entry, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::notices::Disk;
use hangar_backup_server::store::{NewRun, StoreError};
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::fakes::*;
use common::Server;

const DAY: i64 = 24 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// A backup of so many days ago with these folders below `/home/me` and so many files in each, all
/// with this content.
async fn back_up_at(
    app: &App,
    job: NewRun,
    days_ago: i64,
    folders: &[(&str, u32)],
    content: &[u8],
    state: RunState,
) -> i64 {
    let store = &app.store;
    let run = start(store, job).await;
    put(store, run, content).await.unwrap();
    let whole: bool = sqlx::query_scalar(
        "SELECT json_extract(settings, '$.paths[0]') = '/' FROM jobs WHERE id = ?",
    )
    .bind(job.job)
    .fetch_one(&store.pool())
    .await
    .unwrap();
    // A list has nothing outside of the paths of its job.
    let mut entries: Vec<Entry> = if whole { home() } else { Vec::new() };
    for (name, files) in folders {
        entries.push(folder(&format!("/home/me/{name}")));
        for n in 0..*files {
            entries.push(file(&format!("/home/me/{name}/{n:03}"), &[content]));
        }
    }
    entries.sort_by(|one, other| compare_paths(&one.path, &other.path));
    store.put_page(run, 0, entries).await.unwrap();
    store.finish_run(run, end(state, 1)).await.unwrap();
    sqlx::query("UPDATE runs SET started_ms = ? WHERE id = ?")
        .bind(now_ms() - days_ago * DAY)
        .bind(run.run)
        .execute(&store.pool())
        .await
        .unwrap();
    store.compare_new().await.unwrap();
    run.run
}

async fn good(app: &App, job: NewRun, days_ago: i64, folders: &[(&str, u32)], content: &[u8]) {
    back_up_at(app, job, days_ago, folders, content, RunState::Succeeded).await;
}

async fn set(app: &App, job: NewRun, paths: Value, chosen_ms: i64) {
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.paths', json(?)), chosen_ms = ?
         WHERE id = ?",
    )
    .bind(paths.to_string())
    .bind(chosen_ms)
    .bind(job.job)
    .execute(&app.store.pool())
    .await
    .unwrap();
}

async fn concerns(app: &App) -> Vec<Concern> {
    app.store.concerns().await.unwrap()
}

async fn emptied(app: &App) -> Vec<String> {
    let concerns = concerns(app).await.into_iter();
    concerns
        .map(|concern| {
            assert_eq!(concern.what, ConcernKind::FolderEmpty);
            concern.path.unwrap()
        })
        .collect()
}

#[tokio::test]
async fn a_folder_that_lost_all_its_files_is_missed_until_it_has_some() {
    let folders = Folders::new("concerns-folder");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let paths = json!(["/home/me/a", "/home/me/ab", "/home/me/b"]);
    set(&app, job, paths, 0).await;
    good(&app, job, 9, &[("a", 10), ("b", 9)], b"1").await;
    assert!(emptied(&app).await.is_empty(), "nothing to compare with");
    // Nine files may well go, and with `ab` beside it `a` is still empty.
    good(&app, job, 8, &[("a", 0), ("ab", 20), ("b", 0)], b"1").await;
    assert_eq!(emptied(&app).await, ["/home/me/a"]);
    let first = concerns(&app).await.remove(0);
    assert_eq!(first.job_id, job.job);
    assert!((first.at - (now_ms() - 8 * DAY) / 1000).abs() < 60);

    // Still empty: the same one.
    good(&app, job, 7, &[("a", 0), ("ab", 20)], b"1").await;
    assert_eq!(concerns(&app).await[0].id, first.id);
    good(&app, job, 6, &[("a", 1), ("ab", 20)], b"1").await;
    assert!(emptied(&app).await.is_empty());
    good(&app, job, 5, &[("a", 12), ("ab", 20)], b"1").await;
    // One that is left is enough.
    good(&app, job, 4, &[("a", 1), ("ab", 20)], b"1").await;
    assert!(emptied(&app).await.is_empty());
}

#[tokio::test]
async fn a_dismissed_one_stays_silent_until_it_was_over() {
    let folders = Folders::new("concerns-dismissed");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    set(&app, job, json!(["/home/me/a"]), 0).await;
    good(&app, job, 9, &[("a", 10)], b"1").await;
    good(&app, job, 8, &[("a", 0)], b"1").await;
    let id = concerns(&app).await[0].id;
    let first = app.store.dismiss_concern(id).await.unwrap();
    assert_eq!(first.as_deref(), Some("j"));
    assert_eq!(app.store.dismiss_concern(id).await.unwrap(), None);
    let none = app.store.dismiss_concern(id + 1).await;
    assert!(matches!(none, Err(StoreError::NoConcern(_))), "{none:?}");
    good(&app, job, 7, &[("a", 0)], b"1").await;
    assert!(emptied(&app).await.is_empty());

    good(&app, job, 6, &[("a", 10)], b"1").await;
    good(&app, job, 5, &[("a", 0)], b"1").await;
    let again = concerns(&app).await;
    assert_eq!(again.len(), 1);
    assert_ne!(again[0].id, id, "a late answer dismisses no other one");
}

#[tokio::test]
async fn other_settings_and_gaps_are_no_emptied_folder() {
    let folders = Folders::new("concerns-settings");
    let app = app(&folders).await;
    let store = &app.store;
    let chosen = add_job(store, 1).await;
    set(&app, chosen, json!(["/home/me/a"]), 0).await;
    good(&app, chosen, 9, &[("a", 10)], b"1").await;
    // Such as a new exclude.
    let paths = json!(["/home/me/a"]);
    set(&app, chosen, paths, now_ms() - 8 * DAY).await;
    good(&app, chosen, 7, &[("a", 0)], b"1").await;
    assert!(emptied(&app).await.is_empty());

    // The path itself is missing: the backup says so.
    let lacking = add_job(store, 2).await;
    set(&app, lacking, json!(["/home/me/a", "/home/me/b"]), 0).await;
    good(&app, lacking, 9, &[("a", 10)], b"1").await;
    let run = start(store, lacking).await;
    let page = vec![folder("/home/me/b")];
    store.put_page(run, 0, page).await.unwrap();
    store
        .finish_run(run, end(RunState::Warnings, 1))
        .await
        .unwrap();
    sqlx::query("UPDATE runs SET lacks_path = 1 WHERE id = ?")
        .bind(run.run)
        .execute(&store.pool())
        .await
        .unwrap();
    store.compare_new().await.unwrap();
    assert!(emptied(&app).await.is_empty());

    // A path that was taken out of the job is nobody's worry any more.
    let left = add_job(store, 3).await;
    set(&app, left, json!(["/home/me/a", "/home/me/b"]), 0).await;
    good(&app, left, 9, &[("a", 10), ("b", 10)], b"1").await;
    good(&app, left, 8, &[("a", 0), ("b", 0)], b"1").await;
    assert_eq!(emptied(&app).await.len(), 2);
    set(&app, left, json!(["/home/me/b"]), now_ms()).await;
    assert_eq!(emptied(&app).await, ["/home/me/b"]);
}

/// Backups each day from `first` to `last` days ago; the content of each is new when `changes`.
async fn daily(app: &App, job: NewRun, first: i64, last: i64, changes: bool) {
    for day in (last..=first).rev() {
        let content = match changes {
            true => day.to_string(),
            false => "the same".to_owned(),
        };
        good(app, job, day, &[("a", 1)], content.as_bytes()).await;
    }
}

#[tokio::test]
async fn a_job_that_finds_nothing_new_any_more_is_missed() {
    let folders = Folders::new("concerns-still");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    daily(&app, job, 40, 30, true).await;
    // The first of them brings the content that then stays, and 21 days lie between 28 and 7.
    daily(&app, job, 29, 8, false).await;
    assert!(concerns(&app).await.is_empty());
    daily(&app, job, 7, 7, false).await;
    let still = concerns(&app).await;
    assert_eq!(still.len(), 1);
    assert_eq!(still[0].what, ConcernKind::NothingNew);
    assert_eq!(still[0].path, None);
    // The beginning of the time without anything new, not the backup that showed it.
    let began = (now_ms() - 28 * DAY) / 1000;
    assert!((still[0].at - began).abs() < 60, "{}", still[0].at - began);
    daily(&app, job, 6, 6, false).await;
    assert_eq!(concerns(&app).await, still, "the same one");

    app.store.dismiss_concern(still[0].id).await.unwrap();
    daily(&app, job, 5, 5, false).await;
    assert!(concerns(&app).await.is_empty());
    daily(&app, job, 4, 4, true).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM concerns")
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    assert_eq!(left, 0, "over");
}

#[tokio::test]
async fn a_quiet_job_and_new_settings_are_none() {
    let folders = Folders::new("concerns-quiet");
    let app = app(&folders).await;
    let quiet = add_job(&app.store, 1).await;
    daily(&app, quiet, 60, 1, false).await;
    assert!(concerns(&app).await.is_empty(), "never anything new");

    let chosen = add_job(&app.store, 2).await;
    daily(&app, chosen, 40, 30, true).await;
    let paths = json!(["/"]);
    set(&app, chosen, paths, now_ms() - 20 * DAY - DAY / 2).await;
    daily(&app, chosen, 29, 1, false).await;
    assert!(concerns(&app).await.is_empty(), "chosen anew meanwhile");
}

#[tokio::test]
async fn each_is_told_once_and_its_end() {
    let folders = Folders::new("concerns-notices");
    let web = Web::start().await;
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    set(&app, job, json!(["/home/me/a", "/home/me/b"]), 0).await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": ["folder_empty", "nothing_new"], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
    let round = async |hours: i64| {
        let now = now_ms() + hours * DAY / 24;
        let disk = Some(Disk {
            free: 1 << 40,
            total: 1 << 41,
        });
        app.notices.look(disk, now).await.unwrap();
        let sent = app.notices.deliver(&app.outgoing, now).await;
        sent.unwrap();
        let got = web.take().into_iter();
        got.map(|got| (got.body["event"].clone(), got.body["over"].clone()))
            .collect::<Vec<_>>()
    };
    good(&app, job, 9, &[("a", 10), ("b", 10)], b"1").await;
    assert!(round(0).await.is_empty());
    good(&app, job, 8, &[("a", 0), ("b", 10)], b"1").await;
    assert_eq!(round(0).await, [(json!("folder_empty"), json!(false))]);
    assert!(round(0).await.is_empty());
    // Another folder of the same job is news of its own, but not the next minute.
    good(&app, job, 7, &[("a", 0), ("b", 0)], b"1").await;
    assert!(round(1).await.is_empty());
    assert_eq!(round(6).await, [(json!("folder_empty"), json!(false))]);
    for concern in concerns(&app).await {
        app.store.dismiss_concern(concern.id).await.unwrap();
    }
    assert_eq!(round(7).await, [(json!("folder_empty"), json!(true))]);
    assert!(round(14).await.is_empty());
}

#[tokio::test]
async fn the_overview_shows_them_and_the_admin_dismisses() {
    let server = Server::start("concerns-http").await;
    let cookie = server.set_up().await;
    let job = add_job(&server.app.store, 1).await;
    set(&server.app, job, json!(["/home/me/a"]), 0).await;
    good(&server.app, job, 9, &[("a", 10)], b"1").await;
    good(&server.app, job, 8, &[("a", 0)], b"1").await;
    let shown = server.web("GET", "/overview", &cookie, Value::Null).await;
    let concern = &shown.body["concerns"][0];
    assert_eq!(concern["what"], "folder_empty");
    assert_eq!(concern["path"], "/home/me/a");
    let path = format!("/concerns/{}/dismiss", concern["id"]);
    for _ in 0..2 {
        let dismissed = server.web("POST", &path, &cookie, Value::Null).await;
        assert_eq!(dismissed.status, 204, "{}", dismissed.text);
    }
    let shown = server.web("GET", "/overview", &cookie, Value::Null).await;
    assert_eq!(shown.body["concerns"], json!([]));
    let done = server.web("GET", "/activity", &cookie, Value::Null).await;
    assert_eq!(done.text.matches("alarm_dismissed").count(), 1);
    assert!(!done.text.contains("/home/me/a"), "no path in the log");
    let none = server
        .web("POST", "/concerns/99/dismiss", &cookie, Value::Null)
        .await;
    assert_eq!((none.status, none.code()), (404, "not_found"));
    server.stop().await;
}
