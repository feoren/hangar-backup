//! What a computer is told from afar (ADR 0007): a pause, a limit, waking up and a newer agent; and
//! the report of the week.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use hangar_backup_protocol::{reason, Reason, RunState, Trigger};
use hangar_backup_server::app::App;
use hangar_backup_server::devices::Devices;
use hangar_backup_server::notices::CopyFigure;
use hangar_backup_server::store::{NewRun, StoreError};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use sqlx::sqlite::SqlitePool;

mod common;
use common::backups::*;
use common::fakes::Web;
use common::{enrollment, root, Answer, Server};

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const GIB: u64 = 1024 * 1024 * 1024;
const ALL: &str = "pause,wake,update,trial_proof";

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

struct Setup {
    server: Server,
    cookie: String,
    token: String,
    device: i64,
}

impl Setup {
    async fn new(test: &str) -> Self {
        Self::with(Server::start(test).await).await
    }

    async fn with(server: Server) -> Self {
        let cookie = server.set_up().await;
        let body = enrollment(&server.invite(&cookie).await.code);
        let enrolled = server.agent("POST", "/enroll", "", body).await.body;
        Self {
            token: enrolled["token"].as_str().unwrap().to_owned(),
            device: enrolled["device_id"].as_i64().unwrap(),
            server,
            cookie,
        }
    }

    async fn web(&self, method: &str, path: &str, body: Value) -> Answer {
        self.server.web(method, path, &self.cookie, body).await
    }

    /// `PUT` and the like for this device.
    async fn set(&self, method: &str, what: &str, body: Value) -> Answer {
        let path = format!("/devices/{}/{what}", self.device);
        self.web(method, &path, body).await
    }

    async fn agent(&self, method: &str, path: &str, body: Value) -> Answer {
        self.server.agent(method, path, &self.token, body).await
    }

    async fn poll(&self, revision: i64, features: &str) -> Value {
        let path = format!(
            "/poll?revision={revision}&agent_version=0.1.0&features={features}&target=linux-x86_64"
        );
        let answer = self.agent("GET", &path, Value::Null).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body
    }

    async fn shown(&self) -> Value {
        let answer = self.web("GET", "/devices", Value::Null).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body[0].clone()
    }

    async fn job(&self) -> i64 {
        let settings = json!({
            "name": "Documents", "enabled": true, "method": "incremental", "paths": ["/"],
            "excludes": [],
            "schedules": [{ "kind": "incremental", "weekdays": [0, 1, 2, 3, 4, 5, 6], "minute": 60 }],
            "retention": { "keep_last": null, "keep_days": null }
        });
        let answer = self.set("POST", "jobs", settings).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body["id"].as_i64().unwrap()
    }

    fn new_run(&self, job: i64, trigger: Trigger) -> NewRun {
        NewRun {
            device: self.device,
            job,
            kind: hangar_backup_protocol::BackupKind::Full,
            trigger,
        }
    }

    fn pool(&self) -> SqlitePool {
        self.server.app.store.pool()
    }
}

#[tokio::test]
async fn a_pause_is_told_at_both_ends_and_ends_by_the_clock_of_the_server() {
    let test = Setup::new("pause-ends").await;
    let hour = json!({ "minutes": 60 });
    assert_eq!(
        test.set("PUT", "pause", hour.clone()).await.code(),
        "unsupported"
    );
    let config = test.poll(-1, ALL).await["config"].clone();
    assert_eq!(config["takes_pause"], true);
    assert_eq!(config["pause"], Value::Null);
    let revision = config["revision"].as_i64().unwrap();

    for minutes in [0, 7 * 24 * 60 + 1] {
        let answer = test
            .set("PUT", "pause", json!({ "minutes": minutes }))
            .await;
        assert_eq!((answer.status, answer.code()), (422, "pause"));
    }
    assert_eq!(test.shown().await["pause"], Value::Null);

    let before = now_ms();
    assert_eq!(test.set("PUT", "pause", hour).await.status, 204);
    let config = test.poll(revision, ALL).await["config"].clone();
    let pause = &config["pause"];
    assert_eq!(pause["by"], "admin");
    let until = pause["until_ms"].as_i64().unwrap();
    assert!((before + HOUR..now_ms() + HOUR + 1).contains(&until));
    assert_eq!(until - pause["since_ms"].as_i64().unwrap(), HOUR);
    let device = test.shown().await;
    assert_eq!(
        (&device["pause"], &device["can_pause"]),
        (pause, &json!(true))
    );

    // Nothing changes before its end; then the device hears of it.
    let paused = config["revision"].as_i64().unwrap();
    test.server.app.tidy(until - 1).await;
    assert_eq!(test.poll(paused, ALL).await["config"], Value::Null);
    test.server.app.tidy(until).await;
    let config = test.poll(paused, ALL).await["config"].clone();
    assert!(config["revision"].as_i64().unwrap() > paused);
    assert_eq!(config["pause"], Value::Null);

    // Without an end it stays, until somebody goes on.
    let open = json!({ "minutes": null });
    assert_eq!(test.set("PUT", "pause", open).await.status, 204);
    test.server.app.tidy(now_ms() + 300 * DAY).await;
    assert_eq!(test.shown().await["pause"]["until_ms"], Value::Null);
    // Also when the agent went back to a version that knows no pause.
    test.poll(-1, "trial_proof").await;
    assert_eq!(test.set("DELETE", "pause", Value::Null).await.status, 204);
    assert_eq!(test.shown().await["pause"], Value::Null);
    let gone = test.web("PUT", "/devices/99/pause", json!({ "minutes": 1 }));
    assert_eq!(gone.await.status, 404);
}

#[tokio::test]
async fn an_open_poll_hears_of_a_pause_at_once() {
    let long = Duration::from_secs(60);
    let server = Server::start_in(&root("pause-poll"), true, long).await;
    let test = Setup::with(server).await;
    let revision = test.poll(-1, ALL).await["config"]["revision"]
        .as_i64()
        .unwrap();
    let (told, set) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(20), test.poll(revision, ALL)),
        async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            test.set("PUT", "pause", json!({ "minutes": 5 })).await
        }
    );
    assert_eq!(set.status, 204);
    assert_eq!(told.unwrap()["config"]["pause"]["by"], "admin");
}

#[tokio::test]
async fn the_later_change_of_a_pause_counts() {
    let test = Setup::new("pause-later").await;
    test.poll(-1, ALL).await;
    let device = |pause: Value, seconds_ago: u64| {
        let body = json!({ "pause": pause, "seconds_ago": seconds_ago });
        test.agent("PUT", "/pause", body)
    };
    // Said without a connection and told later: the time runs from the change.
    let before = now_ms();
    assert_eq!(device(json!({ "minutes": 60 }), 600).await.status, 204);
    let pause = test.shown().await["pause"].clone();
    assert_eq!(pause["by"], "device");
    let until = pause["until_ms"].as_i64().unwrap();
    assert!((before + 50 * MINUTE..=now_ms() + 50 * MINUTE).contains(&until));

    // The admin goes on; what the device did before that no longer counts, but it has to hear so.
    assert_eq!(test.set("DELETE", "pause", Value::Null).await.status, 204);
    let revision = test.poll(-1, ALL).await["config"]["revision"]
        .as_i64()
        .unwrap();
    assert_eq!(device(json!({ "minutes": null }), 300).await.status, 204);
    let config = test.poll(revision, ALL).await["config"].clone();
    assert!(config["revision"].as_i64().unwrap() > revision);
    assert_eq!(config["pause"], Value::Null);

    // The other way round.
    assert_eq!(
        test.set("PUT", "pause", json!({ "minutes": null }))
            .await
            .status,
        204
    );
    assert_eq!(device(Value::Null, 300).await.status, 204);
    assert_eq!(test.shown().await["pause"]["by"], "admin");
    assert_eq!(device(Value::Null, 0).await.status, 204);
    assert_eq!(test.shown().await["pause"], Value::Null);

    let long_ago = "UPDATE devices SET pause_changed_ms = 0";
    sqlx::query(long_ago).execute(&test.pool()).await.unwrap();
    // One that is over by now is none, and no number of a device breaks anything.
    assert_eq!(device(json!({ "minutes": 1 }), u64::MAX).await.status, 204);
    assert_eq!(test.shown().await["pause"], Value::Null);
    assert_eq!(device(json!({ "minutes": 0 }), 0).await.code(), "pause");
    sqlx::query(long_ago).execute(&test.pool()).await.unwrap();
    // The end of a pause by the clock is no change of anybody: a word from before it still counts.
    assert_eq!(device(json!({ "minutes": 1 }), 30).await.status, 204);
    test.server.app.tidy(now_ms() + 2 * MINUTE).await;
    assert_eq!(device(json!({ "minutes": 60 }), 10).await.status, 204);
    assert_eq!(test.shown().await["pause"]["by"], "device");
}

#[tokio::test]
async fn backups_and_trials_wait_for_the_end_of_a_pause_and_restores_do_not() {
    let test = Setup::new("pause-orders").await;
    test.poll(-1, ALL).await;
    let job = test.job().await;
    let app = &test.server.app;
    let snapshot = back_up(&app.store, test.new_run(job, Trigger::Manual), &[b"file"]).await;
    let run = json!({ "kind": "full" });
    // Both ordered before the pause.
    let ordered = test
        .web("POST", &format!("/jobs/{job}/run"), run.clone())
        .await;
    assert_eq!(ordered.status, 200, "{}", ordered.text);
    assert_eq!(
        test.set("PUT", "pause", json!({ "minutes": null }))
            .await
            .status,
        204
    );

    for (path, body) in [("run", run), ("trial", Value::Null)] {
        let answer = test.web("POST", &format!("/jobs/{job}/{path}"), body).await;
        assert_eq!((answer.status, answer.code()), (409, "paused"), "{path}");
    }
    let restore = json!({ "paths": ["/home/me/00000.txt"], "target": { "type": "original" }, "existing": "keep" });
    let restore = test
        .web("POST", &format!("/snapshots/{snapshot}/restore"), restore)
        .await;
    assert_eq!(restore.status, 200, "{}", restore.text);
    let commands = test.poll(-1, ALL).await["commands"].clone();
    let types: Vec<&str> = commands
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["action"].as_str().unwrap())
        .collect();
    assert_eq!(types, ["restore"]);
    // No trial of the plan either.
    assert!(!app.commands.try_next(&app.store, now_ms()).await.unwrap());

    assert_eq!(test.set("DELETE", "pause", Value::Null).await.status, 204);
    let commands = test.poll(-1, ALL).await["commands"].to_string();
    assert!(commands.contains("run_job"), "{commands}");

    // One that waits longer than an order may says why it went.
    test.set("PUT", "pause", json!({ "minutes": null })).await;
    app.tidy(now_ms() + 2 * DAY).await;
    let id = ordered.body["id"].as_i64().unwrap();
    let status = test
        .web("GET", &format!("/commands/{id}"), Value::Null)
        .await;
    assert_eq!(
        status.body["result"]["reason"]["code"],
        reason::PAUSED,
        "{}",
        status.text
    );
}

#[tokio::test]
async fn a_held_run_lives_and_one_that_waited_too_long_is_no_trouble() {
    let folders = Folders::new("pause-held");
    let web = Web::start().await;
    let app = app(&folders).await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": ["backup_failed", "backup_overdue"], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let run = start(&app.store, job).await;
    assert!(!app
        .store
        .progress(run, &Default::default(), true)
        .await
        .unwrap());
    let held = |app: &std::sync::Arc<App>| {
        let app = app.clone();
        async move { app.jobs.run(run.run).await.unwrap().held }
    };
    assert!(held(&app).await);
    let sign: i64 = sqlx::query_scalar("SELECT sign_ms FROM runs WHERE id = ?")
        .bind(run.run)
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    assert!(now_ms() - sign < MINUTE, "it is not taken for silent");
    app.store
        .progress(run, &Default::default(), false)
        .await
        .unwrap();
    assert!(!held(&app).await);
    app.store
        .progress(run, &Default::default(), true)
        .await
        .unwrap();
    let mut over = end(RunState::Failed, 0);
    over.reason = Some(Reason {
        code: reason::PAUSED.into(),
        detail: None,
    });
    app.store.finish_run(run, over).await.unwrap();
    assert!(!held(&app).await);
    let report = app.store.report(run.run).await.unwrap();
    assert_eq!(report.reason.unwrap().code, reason::PAUSED);

    let told = || async {
        app.notices
            .deliver(&app.outgoing, now_ms() + 40 * DAY)
            .await
            .unwrap();
        web.take()
    };
    app.notices.look(None, now_ms()).await.unwrap();
    assert!(told().await.is_empty());

    // Overdue goes on counting, and says that the device is paused.
    sqlx::query(
        "UPDATE jobs SET scheduled_ms = ?, settings = json_set(settings, '$.schedules',
           json('[{\"kind\":\"full\",\"weekdays\":[0,1,2,3,4,5,6],\"minute\":0}]'))",
    )
    .bind(now_ms())
    .execute(&app.store.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE devices SET pause_since_ms = 1, paused_by = 'admin'")
        .execute(&app.store.pool())
        .await
        .unwrap();
    app.notices.look(None, now_ms() + 6 * DAY).await.unwrap();
    let got = told().await;
    assert_eq!(got[0].body["event"], "backup_overdue");
    let text = got[0].body["text"].as_str().unwrap();
    assert!(
        text.contains("are paused") && !text.contains("switched on"),
        "{text}"
    );
    // A failure of another kind is still told.
    sqlx::query("UPDATE devices SET pause_since_ms = NULL, paused_by = NULL")
        .execute(&app.store.pool())
        .await
        .unwrap();
    let run = start(&app.store, job).await;
    app.store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    app.notices.look(None, now_ms() + 6 * DAY).await.unwrap();
    assert_eq!(told().await[0].body["event"], "backup_failed");
}

#[tokio::test]
async fn waking_up_is_a_setting_of_the_device() {
    let test = Setup::new("wake").await;
    let wake = json!({ "wake": true });
    assert_eq!(
        test.set("PUT", "wake", wake.clone()).await.code(),
        "unsupported"
    );
    let config = test.poll(-1, ALL).await["config"].clone();
    assert_eq!(config["wake"], false);
    assert_eq!(test.set("PUT", "wake", wake).await.status, 204);
    let revision = config["revision"].as_i64().unwrap();
    let config = test.poll(revision, ALL).await["config"].clone();
    assert_eq!(config["wake"], true);
    let device = test.shown().await;
    assert_eq!(
        (&device["wake"], &device["can_wake"]),
        (&json!(true), &json!(true))
    );
    // An agent that cannot is not told, and hears of it as soon as it can.
    let old = test.poll(-1, "trial_proof").await["config"].clone();
    assert_eq!(old["wake"], false);
    let anew = test.poll(old["revision"].as_i64().unwrap(), ALL).await;
    assert_eq!(anew["config"]["wake"], true);
}

async fn used(app: &App) -> (i64, Option<i64>) {
    sqlx::query_as("SELECT used_bytes, used_ms FROM devices ORDER BY id LIMIT 1")
        .fetch_one(&app.store.pool())
        .await
        .unwrap()
}

/// Lower than anybody may set it over the network.
async fn limit(app: &App, bytes: i64) {
    sqlx::query("UPDATE devices SET quota_bytes = ?")
        .bind(bytes)
        .execute(&app.store.pool())
        .await
        .unwrap();
}

async fn failed_runs(app: &App) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE state = 'failed'")
        .fetch_one(&app.store.pool())
        .await
        .unwrap()
}

/// Measures without the rest between two measurements.
async fn measure(app: &App) {
    for of in app.store.unmeasured().await.unwrap() {
        let done = app.store.measure_device(&of, now_ms(), || false).await;
        assert!(done.unwrap());
    }
}

#[tokio::test]
async fn the_use_is_what_the_chunks_take_on_the_disk_each_once() {
    let folders = Folders::new("quota-measured");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let other = add_job(&app.store, 2).await;
    app.measure_use(now_ms()).await.unwrap();
    assert_eq!(used(&app).await.0, 0);
    assert!(app.store.unmeasured().await.unwrap().is_empty());

    let (one, mut two) = (vec![7; 5000], vec![0; 9000]);
    getrandom::fill(&mut two).unwrap();
    back_up(&app.store, job, &[&one, &two, &one]).await;
    back_up(&app.store, job, &[&one]).await;
    let on_disk = |folders: &Folders| -> i64 {
        let files = folders.files("chunks");
        let sizes = files.iter().map(|file| file.metadata().unwrap().len());
        // As many blocks as the smallest file takes.
        let sizes = sizes.map(|bytes| bytes.max(4096));
        i64::try_from(sizes.sum::<u64>()).unwrap()
    };
    measure(&app).await;
    let both = on_disk(&folders);
    assert_eq!(used(&app).await.0, both);
    assert!(
        app.store.unmeasured().await.unwrap().is_empty(),
        "nothing changed"
    );
    // What two devices share counts for both, and what only the other has does not.
    back_up(&app.store, other, &[&two, &[9; 100]]).await;
    measure(&app).await;
    assert_eq!(used(&app).await.0, both);
    assert!(on_disk(&folders) > both);
    // Stopped halfway it keeps the older number.
    back_up(&app.store, job, &[&[1; 3000]]).await;
    let of = app.store.unmeasured().await.unwrap().remove(0);
    assert!(!app.store.measure_device(&of, 5, || true).await.unwrap());
    assert_eq!(used(&app).await.0, both);
}

#[tokio::test]
async fn above_its_limit_no_backup_of_a_device_begins_and_none_is_deleted() {
    let folders = Folders::new("quota-refused");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let first = back_up(&app.store, job, &[&[1; 5000]]).await;
    let second = back_up(&app.store, job, &[&[2; 5000]]).await;
    let running = start(&app.store, job).await;
    limit(&app, 1).await;
    measure(&app).await;
    // The one that runs goes on.
    assert!(!app
        .store
        .progress(running, &Default::default(), false)
        .await
        .unwrap());
    let cancelled = end(RunState::Cancelled, 0);
    app.store.finish_run(running, cancelled).await.unwrap();

    let scheduled = NewRun {
        trigger: Trigger::Schedule,
        ..job
    };
    for _ in 0..3 {
        let refused = app.store.start_run(scheduled, None).await;
        assert!(matches!(refused, Err(StoreError::Quota)), "{refused:?}");
    }
    assert_eq!(
        failed_runs(&app).await,
        1,
        "one for the time, not one a try"
    );
    let run: i64 = sqlx::query_scalar("SELECT id FROM runs WHERE state = 'failed'")
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    let report = app.store.report(run).await.unwrap();
    assert_eq!(report.reason.unwrap().code, reason::QUOTA);
    // The next time of a job of every day.
    sqlx::query("UPDATE runs SET started_ms = started_ms - ? WHERE id = ?")
        .bind(DAY - HOUR)
        .bind(run)
        .execute(&app.store.pool())
        .await
        .unwrap();
    assert!(app.store.start_run(scheduled, None).await.is_err());
    assert_eq!(failed_runs(&app).await, 2);
    // Whoever starts one by hand sees each.
    assert!(app.store.start_run(job, None).await.is_err());
    assert_eq!(failed_runs(&app).await, 3);
    assert_eq!(left(&app).await, [first, second]);

    // A newer backup does not lift it, also while it is not measured yet.
    limit(&app, i64::MAX).await;
    let third = back_up(&app.store, job, &[&[3; 10]]).await;
    limit(&app, 1).await;
    assert!(app.store.start_run(job, None).await.is_err());
    // After one is deleted the old number says nothing any more.
    app.store.delete_snapshot(third).await.unwrap();
    app.store.delete_snapshot(first).await.unwrap();
    let run = start(&app.store, job).await;
    app.store
        .finish_run(run, end(RunState::Cancelled, 0))
        .await
        .unwrap();
    measure(&app).await;
    assert!(app.store.start_run(job, None).await.is_err());
    limit(&app, used(&app).await.0 + 1).await;
    start(&app.store, job).await;
}

#[tokio::test]
async fn the_limit_over_the_network() {
    let test = Setup::new("quota-routes").await;
    let job = test.job().await;
    let quota = |bytes: Value| test.set("PUT", "quota", json!({ "bytes": bytes }));
    let low = quota(json!(GIB - 1)).await;
    assert_eq!((low.status, low.code()), (422, "quota"));
    assert_eq!(quota(json!(u64::MAX)).await.status, 422);
    assert_eq!(quota(json!(GIB)).await.status, 204);
    let shown = test.shown().await["quota"].clone();
    assert_eq!(
        (&shown["bytes"], &shown["measured_ms"]),
        (&json!(GIB), &Value::Null)
    );
    let app = &test.server.app;
    back_up(
        &app.store,
        test.new_run(job, Trigger::Manual),
        &[&[1; 5000]],
    )
    .await;
    measure(app).await;
    let shown = test.shown().await["quota"].clone();
    assert!(shown["used_bytes"].as_i64().unwrap() > 0 && shown["measured_ms"].is_i64());
    limit(app, 1).await;
    let start = json!({ "job_id": job, "kind": "incremental", "trigger": "schedule" });
    let answer = test.agent("POST", "/runs", start.clone()).await;
    assert_eq!((answer.status, answer.code()), (409, "quota"));
    assert_eq!(quota(Value::Null).await.status, 204);
    assert_eq!(test.agent("POST", "/runs", start).await.status, 200);
}

#[tokio::test]
async fn a_limit_that_is_near_is_told_once_also_across_a_restart() {
    let folders = Folders::new("quota-near");
    let web = Web::start().await;
    let first = app(&folders).await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": ["quota_near"], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    first.notices.save(settings).await.unwrap();
    let job = add_job(&first.store, 1).await;
    back_up(&first.store, job, &[&[1; 5000]]).await;
    let step = AtomicI64::new(0);
    let round = |app: std::sync::Arc<App>, percent: i64| {
        let (web, step) = (&web, &step);
        async move {
            // Far apart, so that nothing is held back.
            let now = now_ms() + step.fetch_add(1, Ordering::Relaxed) * DAY;
            limit(&app, used(&app).await.0 * 100 / percent).await;
            app.notices.look(None, now).await.unwrap();
            app.notices.deliver(&app.outgoing, now).await.unwrap();
            let got = web.take().into_iter();
            got.map(|got| (got.body["over"] == true, got.body))
                .collect::<Vec<_>>()
        }
    };
    limit(&first, 100).await;
    first.notices.look(None, now_ms()).await.unwrap();
    assert!(web.take().is_empty(), "not measured yet");
    measure(&first).await;
    assert!(round(first.clone(), 78).await.is_empty());
    let told = round(first.clone(), 81).await;
    assert_eq!((told.len(), told[0].0), (1, false));
    assert_eq!(told[0].1["device_name"], "d");
    assert_eq!(told[0].1["job_name"], Value::Null);
    assert!(told[0].1["text"].as_str().unwrap().contains("80 %"));
    assert!(round(first.clone(), 120).await.is_empty());
    close(first).await;
    let app = app(&folders).await;
    for percent in [120, 77, 90] {
        assert!(round(app.clone(), percent).await.is_empty(), "{percent}");
    }
    let told = round(app.clone(), 70).await;
    assert_eq!((told.len(), told[0].0), (1, true));
    assert_eq!(round(app.clone(), 85).await.len(), 1);
    // Without a limit nobody asks any more.
    sqlx::query("UPDATE devices SET quota_bytes = NULL")
        .execute(&app.store.pool())
        .await
        .unwrap();
    app.notices.look(None, now_ms() + 50 * DAY).await.unwrap();
    app.notices
        .deliver(&app.outgoing, now_ms() + 50 * DAY)
        .await
        .unwrap();
    assert!(web.take().is_empty());
}

fn weekly(web: &Web, weekly: Value) -> Value {
    json!({
        "channels": [
            { "type": "webhook", "url": web.url("/hook") },
            { "type": "ntfy", "url": web.url("/"), "topic": "backup", "token": null }
        ],
        "events": [], "overdue_days": 5, "language": "de", "weekly": weekly
    })
}

#[tokio::test]
async fn the_weekly_report_comes_once_a_week_also_across_restarts() {
    let folders = Folders::new("weekly-once");
    let web = Web::start().await;
    let mut app = app(&folders).await;
    let settings = weekly(
        &web,
        json!({ "weekday": 3, "hour": 9, "offset_minutes": 120 }),
    );
    let settings: hangar_backup_protocol::watch::NoticeSettings =
        serde_json::from_value(settings).unwrap();
    app.notices.save(settings.clone()).await.unwrap();
    let begin = now_ms();
    // Nothing for a time before it was set.
    app.notify(begin).await;
    assert!(web.take().is_empty());

    let mut sent = Vec::new();
    for hour in 0..4 * 7 * 24 {
        let now = begin + hour * HOUR + 1000;
        if hour % 50 == 0 {
            close(app).await;
            app = common::backups::app(&folders).await;
        }
        app.notify(now).await;
        let got = web.take();
        assert!(got.is_empty() || got.len() == 2, "every channel");
        if !got.is_empty() {
            sent.push(now);
        }
    }
    assert_eq!(sent.len(), 4);
    for (at, next) in sent.iter().zip(&sent[1..]) {
        assert_eq!(next - at, 7 * DAY);
    }
    // Wednesday, 9 o'clock two hours east: 7 o'clock UTC, within the hour of a round.
    let monday = 4 * DAY;
    let in_week = (sent[0] - monday).rem_euclid(7 * DAY);
    assert!((2 * DAY + 7 * HOUR..2 * DAY + 8 * HOUR + 1000).contains(&in_week));

    // The server was off: made up for within two days and not after that.
    let due = sent[3] - (in_week - 2 * DAY - 7 * HOUR) + 7 * DAY;
    app.notify(due + 2 * DAY + 1).await;
    assert!(web.take().is_empty());
    app.notify(due + 7 * DAY + 2 * DAY).await;
    assert_eq!(web.take().len(), 2);
    app.notify(due + 7 * DAY + 2 * DAY + 1).await;
    assert!(web.take().is_empty());

    // Another day of the same week brings no second one, and a channel that does not take it gets it
    // later.
    let mut changed = settings;
    changed.weekly.as_mut().unwrap().weekday = 5;
    app.notices.save(changed).await.unwrap();
    sqlx::query("UPDATE weekly_state SET planned_ms = 0")
        .execute(&app.store.pool())
        .await
        .unwrap();
    app.notify(due + 9 * DAY + HOUR).await;
    assert!(web.take().is_empty());
    web.answer(500);
    let friday = due + 16 * DAY;
    app.notify(friday).await;
    assert_eq!(web.take().len(), 2);
    web.answer(200);
    app.notify(friday + 2 * MINUTE).await;
    assert_eq!(web.take().len(), 2);
    app.notify(friday + 10 * MINUTE).await;
    assert!(web.take().is_empty());
}

#[tokio::test]
async fn the_weekly_report_tells_how_each_computer_did() {
    let folders = Folders::new("weekly-text");
    let web = Web::start().await;
    let app = app(&folders).await;
    let settings = weekly(
        &web,
        json!({ "weekday": 1, "hour": 0, "offset_minutes": 60 }),
    );
    let settings: hangar_backup_protocol::watch::NoticeSettings =
        serde_json::from_value(settings).unwrap();
    app.notices.save(settings.clone()).await.unwrap();
    let good = add_job(&app.store, 1).await;
    let bad = add_job(&app.store, 2).await;
    for (id, name) in [(good.device, "Atelier"), (bad.device, "Zentrale")] {
        sqlx::query("UPDATE devices SET name = ? WHERE id = ?")
            .bind(name)
            .bind(id)
            .execute(&app.store.pool())
            .await
            .unwrap();
    }
    back_up(&app.store, good, &[b"secret"]).await;
    back_up(&app.store, good, &[b"secret"]).await;
    let old = back_up(&app.store, good, &[b"old"]).await;
    sqlx::query("UPDATE runs SET started_ms = 0, finished_ms = 0 WHERE id = ?")
        .bind(old)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let mut gaps = end(RunState::Warnings, 1);
    gaps.stats.files_skipped = 1;
    gaps.warnings =
        vec![
            serde_json::from_value(json!({ "path": "/home/me/tax.ods", "message": "locked" }))
                .unwrap(),
        ];
    let run = start(&app.store, bad).await;
    app.store.put_page(run, 0, home()).await.unwrap();
    app.store.finish_run(run, gaps).await.unwrap();
    let run = start(&app.store, bad).await;
    app.store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE jobs SET scheduled_ms = 1, settings = json_set(settings, '$.name', 'Fotos',
           '$.schedules', json('[{\"kind\":\"full\",\"weekdays\":[0],\"minute\":0}]')) WHERE id = ?",
    )
    .bind(bad.job)
    .execute(&app.store.pool())
    .await
    .unwrap();
    sqlx::query("UPDATE runs SET started_ms = 1 WHERE device_id = ?")
        .bind(bad.device)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let now = now_ms();
    app.store
        .note_storage(now - 7 * DAY - HOUR, 1_000_000_000, None)
        .await
        .unwrap();
    app.store
        .note_storage(now, 2_500_000_000, None)
        .await
        .unwrap();

    let test = app
        .notices
        .test_weekly(&app.outgoing, CopyFigure::Off, now)
        .await;
    assert_eq!(test.unwrap().errors, [None, None]);
    let mut got = web.take();
    got.sort_by_key(|got| got.path.clone());
    let (ntfy, hook) = (&got[0].body, &got[1].body);
    assert_eq!(ntfy["title"], "Wochenbericht deiner Backups");
    assert_eq!(hook["event"], "weekly");
    assert_eq!(
        (&hook["trial"], &hook["over"]),
        (&json!(true), &json!(false))
    );
    let text = hook["text"].as_str().unwrap();
    assert_eq!(ntfy["message"], text);
    for part in [
        "Gut: 2, Mit Lücken: 1, Fehlgeschlagen: 1\n\nZentrale\n",
        "Zentrale\nGut: 0, Mit Lücken: 1, Fehlgeschlagen: 1\n",
        "Überfällig: Fotos",
        "\n\nAtelier\nGut: 2, Mit Lücken: 0, Fehlgeschlagen: 0\n",
        "Belegter Speicher: 2,5 GB (in 7 Tagen: +1,5 GB)",
        "Letzte Prüfung des Speichers: noch nie",
        "Zweite Kopie vollständig: nicht eingerichtet",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("tax") && !text.contains("/home"), "{text}");
    // The one tried out was not that of the week.
    let sent: i64 = sqlx::query_scalar("SELECT sent_ms FROM weekly_state")
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    assert_eq!(sent, 0);
}

#[tokio::test]
async fn the_time_of_the_weekly_report_is_checked() {
    let test = Setup::new("weekly-settings").await;
    let web = Web::start().await;
    let plan = |weekday: i32, hour: i32, offset: i32| json!({ "weekday": weekday, "hour": hour, "offset_minutes": offset });
    for wrong in [
        plan(0, 8, 0),
        plan(8, 8, 0),
        plan(1, 24, 0),
        plan(1, 8, 841),
        plan(1, 8, -841),
        plan(1, 8, i32::MIN),
    ] {
        let answer = test
            .web("PUT", "/notices", weekly(&web, wrong.clone()))
            .await;
        assert_eq!((answer.status, answer.code()), (422, "notices"), "{wrong}");
    }
    let mut event = weekly(&web, Value::Null);
    event["events"] = json!(["weekly"]);
    assert_eq!(test.web("PUT", "/notices", event).await.code(), "notices");
    let good = plan(7, 23, -840);
    let mut proven = weekly(&web, good.clone());
    proven["password"] = json!(common::PASSWORD);
    let answer = test.web("PUT", "/notices", proven).await;
    assert_eq!(answer.status, 204, "{}", answer.text);
    let kept = test.web("GET", "/notices", Value::Null).await;
    assert_eq!(kept.body["weekly"], good);
    web.answer(500);
    let tried = test.web("POST", "/notices/weekly/test", Value::Null).await;
    assert_eq!(tried.status, 200, "{}", tried.text);
    let errors = tried.body["errors"].as_array().unwrap();
    assert!(errors.len() == 2 && errors.iter().all(Value::is_string));
}

#[tokio::test]
async fn a_newer_agent_is_offered_ordered_and_its_failure_kept() {
    let folder = root("update");
    let test = Setup::with(Server::start_in(&folder, true, Duration::from_millis(50)).await).await;
    let programs = folder.join("agents");
    std::fs::create_dir_all(&programs).unwrap();
    let name = "hangar-backup-agent-linux-x86_64";
    let publish = |version: &str, program: &[u8]| {
        let hash = Sha256::digest(program);
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        let signed = json!({
            "name": name, "version": version, "size": program.len(), "sha256": hash,
            "signature": "0".repeat(128)
        });
        std::fs::write(programs.join(name), program).unwrap();
        std::fs::write(programs.join(format!("{name}.sig")), signed.to_string()).unwrap();
    };
    let order = || test.set("POST", "update", Value::Null);
    publish("0.2.0", b"program");
    assert_eq!(order().await.code(), "unsupported");
    test.poll(-1, "trial_proof").await;
    assert_eq!(
        test.shown().await["update"],
        Value::Null,
        "the agent cannot"
    );
    test.poll(-1, ALL).await;
    assert_eq!(
        test.shown().await["update"],
        json!({ "version": "0.2.0", "order": null })
    );

    // Never the same or an older one, nor one that is not what its signature file says.
    for version in ["0.1.0", "0.0.9"] {
        publish(version, b"program two");
        assert_eq!(order().await.code(), "no_update", "{version}");
    }
    publish("0.2.0", b"a program");
    std::fs::write(programs.join(name), b"another one").unwrap();
    assert_eq!(test.shown().await["update"], Value::Null);
    publish("0.2.0", b"program");

    // Only the names of programs are served.
    let server = &test.server;
    let file = |name: &str| {
        let path = format!("/downloads/{name}");
        async move { server.raw("GET", &path, "", "").await }
    };
    let signature = file("hangar-backup-agent-linux-x86_64.sig").await;
    assert_eq!(signature.status, 200);
    assert_eq!(signature.body["version"], "0.2.0", "{}", signature.text);
    std::fs::write(programs.join("notes.sig"), b"x").unwrap();
    for other in [
        "notes.sig",
        ".sig",
        "hangar-backup-agent-linux-x86_64.sig.sig",
    ] {
        assert_eq!(file(other).await.status, 404, "{other}");
    }

    let ordered = order().await;
    assert_eq!(ordered.status, 200, "{}", ordered.text);
    assert_eq!(order().await.body["id"], ordered.body["id"], "the open one");
    assert_eq!(test.shown().await["update"]["order"]["state"], "waiting");
    // Not taken yet, so the newer one takes its place.
    publish("0.3.0", b"program 3");
    let newer = order().await.body["id"].as_i64().unwrap();
    assert_ne!(ordered.body["id"], newer);
    let commands = test.poll(-1, ALL).await["commands"].clone();
    assert_eq!(commands.as_array().unwrap().len(), 1);
    assert_eq!(commands[0]["action"], "update_agent");
    assert_eq!(commands[0]["version"], "0.3.0");
    // The agent would not hear of a withdrawal, nor of an order for another version.
    let cancel = |id: i64| {
        let path = format!("/commands/{id}/cancel");
        let test = &test;
        async move { test.web("POST", &path, Value::Null).await }
    };
    let refused = cancel(newer).await;
    assert_eq!((refused.status, refused.code()), (409, "handed_out"));
    publish("0.3.1", b"program 3.1");
    assert_eq!(order().await.body["id"], newer);
    // While the agent restarts it names the order nowhere. It stays open and goes out again.
    let commands = test.poll(-1, ALL).await["commands"].clone();
    assert_eq!(commands[0]["id"], newer);
    let hour = 60 * 60 * 1000;
    let created: i64 = sqlx::query_scalar("SELECT created_ms FROM commands WHERE id = ?")
        .bind(newer)
        .fetch_one(&test.pool())
        .await
        .unwrap();
    test.server
        .app
        .commands
        .tidy(created + 23 * hour)
        .await
        .unwrap();
    assert_eq!(test.shown().await["update"]["order"]["state"], "waiting");
    let failed = json!({
        "result": "failed", "message": "no", "reason": { "code": reason::UPDATE_TAKEN_BACK }
    });
    let answer = test
        .agent("POST", &format!("/commands/{newer}/result"), failed)
        .await;
    assert_eq!(answer.status, 204, "{}", answer.text);
    // It says nothing about the version the server has by now, only about its own.
    assert_eq!(
        test.shown().await["update"],
        json!({ "version": "0.3.1", "order": null })
    );
    publish("0.3.0", b"program 3");
    let update = test.shown().await["update"].clone();
    assert_eq!(update["order"]["state"], "failed", "{update}");
    assert_eq!(update["order"]["reason"]["code"], reason::UPDATE_TAKEN_BACK);
    assert!(update["order"]["at_ms"].as_i64().unwrap() > 0);
    // Of another version it says nothing.
    publish("0.4.0", b"program 4");
    assert_eq!(
        test.shown().await["update"],
        json!({ "version": "0.4.0", "order": null })
    );

    // It may be ordered again, and the new agent says that it worked.
    let taken_back = order().await.body["id"].as_i64().unwrap();
    assert_eq!(cancel(taken_back).await.status, 204, "nobody has it yet");
    let again = order().await.body["id"].as_i64().unwrap();
    let path = "/poll?revision=0&agent_version=0.4.0&features=update&target=linux-x86_64";
    assert_eq!(test.agent("GET", path, Value::Null).await.status, 200);
    let done = json!({ "result": "done" });
    let answer = test
        .agent("POST", &format!("/commands/{again}/result"), done)
        .await;
    assert_eq!(answer.status, 204, "{}", answer.text);
    assert_eq!(test.shown().await["update"], Value::Null);
    // A system nobody knows is not kept.
    let path = "/poll?revision=0&agent_version=0.1.0&features=update&target=../../etc";
    test.agent("GET", path, Value::Null).await;
    assert_eq!(test.shown().await["update"], Value::Null);
    let kept: Option<String> = sqlx::query_scalar("SELECT target FROM devices")
        .fetch_one(&test.pool())
        .await
        .unwrap();
    assert_eq!(kept, None);
}

#[tokio::test]
async fn a_database_from_before_keeps_everything() {
    let folders = Folders::new("migration-operation");
    std::fs::create_dir_all(folders.data()).unwrap();
    let path = folders.data().join(DATABASE);
    std::fs::write(&path, b"").unwrap();
    let pool = connect(&path).await;
    let all = sqlx::migrate!("./migrations");
    assert!(all.iter().any(|one| one.version == 14));
    let mut before = sqlx::migrate!("./migrations");
    before.migrations = all.iter().filter(|one| one.version < 14).cloned().collect();
    before.run(&pool).await.unwrap();
    for statement in [
        "INSERT INTO devices (id, name, platform, os_version, agent_version, token_hash, enrolled_ms,
           features, limits, config_revision)
         VALUES (7, 'Laptop', 'linux', '13', '0.1.0', zeroblob(32), 5, 'trial,limits', '{\"upload_kib_per_second\":null,\"wait_on_battery\":true,\"wait_on_metered\":false}', 41)",
        "INSERT INTO jobs (id, device_id, settings) VALUES (3, 7, '{}')",
        "INSERT INTO runs (id, device_id, job_id, kind, started_by, state, started_ms, sign_ms,
           finished_ms, ended_by, lacks_path)
         VALUES (9, 7, 3, 'full', 'schedule', 'failed', 1, 2, 3, 'silent', 1)",
        "INSERT INTO commands (id, device_id, action, snapshot_id, trial, created_ms)
         VALUES (4, 7, x'02', NULL, 1, 6)",
        "INSERT INTO notice_outbox (channel, event, over, created_ms, next_ms, days)
         VALUES (x'03', 'backup_overdue', 0, 8, 8, 5)",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    const TABLES: [&str; 5] = ["devices", "jobs", "runs", "commands", "notice_outbox"];
    // Every column there was, as text.
    let columns = async |table: &str| -> String {
        let names: Vec<String> =
            sqlx::query_scalar("SELECT 'quote(' || name || ')' FROM pragma_table_info(?)")
                .bind(table)
                .fetch_all(&pool)
                .await
                .unwrap();
        names.join(" || ',' || ")
    };
    let read = async |columns: &str, table: &str| -> Vec<String> {
        let statement = format!("SELECT {columns} FROM {table}");
        sqlx::query_scalar(sqlx::AssertSqlSafe(statement))
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let mut kept = Vec::new();
    for table in TABLES {
        let columns = columns(table).await;
        let rows = read(&columns, table).await;
        assert_eq!(rows.len(), 1, "{table}");
        kept.push((table, columns, rows));
    }
    all.run(&pool).await.unwrap();
    for (table, columns, rows) in kept {
        assert_eq!(read(&columns, table).await, rows, "{table}");
    }
    let broken: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(broken, ["ok"]);
    pool.close().await;
    let store = folders.open().await.unwrap();
    let devices = Devices::new(store.pool(), store.lock_clock());
    let device = devices.list(10).await.unwrap().remove(0);
    assert_eq!(
        (device.pause, device.wake, device.can_pause),
        (None, false, false)
    );
    assert_eq!(device.quota.unwrap().measured_ms, None);
    store.close().await;
}

#[tokio::test]
async fn a_rebuilt_database_measures_anew_and_blocks_nobody() {
    let folders = Folders::new("rebuilt-operation");
    let first = app(&folders).await;
    let job = add_job(&first.store, 1).await;
    let snapshot = back_up(&first.store, job, &[&[1; 5000]]).await;
    measure(&first).await;
    let before = used(&first).await.0;
    close(first).await;
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(folders.data().join(format!("{DATABASE}{end}")));
    }
    hangar_backup_server::store::Store::rebuild(&folders.data(), &folders.config())
        .await
        .unwrap();
    let app = app(&folders).await;
    assert_eq!(left(&app).await, [snapshot]);
    limit(&app, 1).await;
    assert_eq!(app.store.unmeasured().await.unwrap().len(), 1);
    measure(&app).await;
    assert_eq!(used(&app).await.0, before);
    assert!(matches!(
        app.store.start_run(job, None).await,
        Err(StoreError::Quota)
    ));
}

#[tokio::test]
async fn no_run_begins_in_a_pause_and_the_agent_learns_the_clock_of_the_server() {
    let test = Setup::new("pause-start").await;
    let job = test.job().await;
    let revision = test.poll(-1, ALL).await["config"]["revision"].as_i64();
    let start = json!({ "job_id": job, "kind": "incremental", "trigger": "schedule" });
    let start = || test.agent("POST", "/runs", start.clone());
    let pause = test.set("PUT", "pause", json!({ "minutes": 60 })).await;
    assert_eq!(pause.status, 204, "{}", pause.text);
    let refused = start().await;
    assert_eq!((refused.status, refused.code()), (409, "paused"));
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs")
        .fetch_one(&test.pool())
        .await
        .unwrap();
    assert_eq!(runs, 0, "nothing went wrong");
    let paused = test.poll(-1, ALL).await["config"]["revision"].as_i64();
    assert!(paused > revision);
    assert_eq!(test.set("DELETE", "pause", Value::Null).await.status, 204);
    assert!(test.poll(-1, ALL).await["config"]["revision"].as_i64() > paused);
    let begun = start().await;
    assert_eq!(begun.status, 200, "{}", begun.text);

    // Its agent reads the distance to the clock of the server from this header, also of a refusal.
    let poll = "/poll?revision=-1&agent_version=0.2.0";
    for answer in [
        refused,
        begun,
        test.agent("GET", poll, Value::Null).await,
        test.server.agent("GET", poll, "wrong", Value::Null).await,
    ] {
        let head = answer.head.to_ascii_lowercase();
        let date = head.lines().find_map(|line| line.strip_prefix("date: "));
        let date = date.unwrap_or_else(|| panic!("no date in {head}"));
        assert!(date.len() == 29 && date.ends_with(" gmt"), "{date}");
    }
}

/// Only the page of a run has its reason, so the lists say it themselves.
#[tokio::test]
async fn a_run_a_pause_ended_is_postponed_in_every_list() {
    let test = Setup::new("postponed").await;
    let job = test.job().await;
    let store = &test.server.app.store;
    for code in [reason::PAUSED, reason::AGENT_STOPPED] {
        let run = start(store, test.new_run(job, Trigger::Manual)).await;
        let mut over = end(RunState::Failed, 0);
        over.reason = Some(Reason {
            code: code.into(),
            detail: None,
        });
        store.finish_run(run, over).await.unwrap();
        let postponed = match code == reason::PAUSED {
            true => json!(true),
            false => Value::Null,
        };
        let get = |path: String| {
            let test = &test;
            async move { test.web("GET", &path, Value::Null).await.body }
        };
        let overview = get("/overview".into()).await;
        let past = overview["history"].as_array().unwrap().last().unwrap();
        for shown in [
            &get(format!("/runs/{}", run.run)).await,
            &get("/runs".into()).await[0],
            &overview["latest"][0],
            past,
        ] {
            assert_eq!(shown["id"], run.run);
            assert_eq!(shown["state"], "failed");
            assert_eq!(shown["postponed"], postponed, "{shown}");
        }
    }
    let days = test
        .web("GET", "/statistics?days=2&offset_minutes=0", Value::Null)
        .await;
    let failed = |day: &Value| day["failed"].as_u64().unwrap();
    let days = days.body;
    assert_eq!(days.as_array().unwrap().iter().map(failed).sum::<u64>(), 1);
}

#[tokio::test]
async fn no_backup_is_ordered_above_the_limit() {
    let test = Setup::new("quota-ordered").await;
    let job = test.job().await;
    let order = || async {
        let path = format!("/jobs/{job}/run");
        let answer = test.web("POST", &path, json!({ "kind": "full" })).await;
        (answer.status, answer.code().to_owned())
    };
    let store = &test.server.app.store;
    let run = start(store, test.new_run(job, Trigger::Manual)).await;
    store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    sqlx::query(
        "UPDATE devices SET quota_bytes = 1, used_bytes = 1, used_of = '0/0', used_until = 0",
    )
    .execute(&test.pool())
    .await
    .unwrap();
    assert_eq!(order().await, (409, "quota".to_owned()));
    sqlx::query("UPDATE devices SET quota_bytes = NULL")
        .execute(&test.pool())
        .await
        .unwrap();
    assert_eq!(order().await.0, 200);
}

/// More polls than the server has connections, each with something to note.
#[tokio::test]
async fn many_polls_with_an_update_do_not_wait_for_each_other() {
    let test = Setup::new("update-many").await;
    test.poll(-1, ALL).await;
    let app = test.server.app.clone();
    let now = now_ms();
    app.commands
        .order_update(test.device, "9.0.0", now)
        .await
        .unwrap();
    let mut polls = tokio::task::JoinSet::new();
    for _ in 0..40 {
        let (app, device) = (app.clone(), test.device);
        polls.spawn(async move {
            let news = app.jobs.news(&app.commands, device, -1, &[]).await;
            news.unwrap().unwrap().1.len()
        });
    }
    let all = tokio::time::timeout(Duration::from_secs(20), polls.join_all());
    assert_eq!(all.await.expect("no poll waits for another"), [1; 40]);
}

/// The list of the devices is what the whole web interface needs.
#[tokio::test]
async fn a_program_that_cannot_be_read_offers_nothing_and_breaks_no_list() {
    let folder = root("update-unreadable");
    let test = Setup::with(Server::start_in(&folder, true, Duration::from_millis(50)).await).await;
    let programs = folder.join("agents");
    std::fs::create_dir_all(&programs).unwrap();
    let program = programs.join("hangar-backup-agent-linux-x86_64");
    std::fs::write(&program, b"program").unwrap();
    let signature = programs.join("hangar-backup-agent-linux-x86_64.sig");
    std::fs::write(&signature, b"{}").unwrap();
    test.poll(-1, ALL).await;
    #[cfg(windows)]
    let _locked = {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).share_mode(0).open(&signature).unwrap()
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&signature, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    assert_eq!(test.shown().await["update"], Value::Null);
    assert_eq!(test.set("POST", "update", Value::Null).await.status, 500);
}
