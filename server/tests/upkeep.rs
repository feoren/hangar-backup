//! The emergency drill, a newer version of the server and how computers look.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Router;
use hangar_backup_server::app::App;
use hangar_backup_server::notices::Disk;
use hangar_backup_server::VERSION;
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::fakes::Web;
use common::{Answer, Server};

const DAY: i64 = 24 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

async fn set(app: &App, statement: &'static str, value: i64) {
    sqlx::query(statement)
        .bind(value)
        .execute(&app.store.pool())
        .await
        .unwrap();
}

struct Admin {
    server: Server,
    cookie: String,
}

impl Admin {
    async fn new(test: &str) -> Self {
        Self::of(Server::start(test).await).await
    }

    async fn of(server: Server) -> Self {
        let cookie = server.set_up().await;
        Self { server, cookie }
    }

    async fn ask(&self, method: &str, path: &str, body: Value) -> Answer {
        self.server.web(method, path, &self.cookie, body).await
    }

    async fn step(&self, step: &str, skipped: bool) -> Answer {
        let body = json!({ "step": step, "skipped": skipped });
        self.ask("POST", "/drill/steps", body).await
    }

    async fn key(&self, key: &str) -> Answer {
        let body = json!({ "recovery_key": key });
        self.ask("POST", "/drill/key", body).await
    }
}

/// What a webhook hears in one round about these events.
async fn round(app: &App, web: &Web, now: i64) -> Vec<(String, bool)> {
    let disk = Some(Disk {
        free: 1 << 40,
        total: 1 << 41,
    });
    app.notices.look(disk, now).await.unwrap();
    app.notices.deliver(&app.outgoing, now).await.unwrap();
    let got = web.take().into_iter();
    got.map(|got| {
        let event = got.body["event"].as_str().unwrap().to_owned();
        (event, got.body["over"].as_bool().unwrap())
    })
    .collect()
}

async fn listen(app: &App, web: &Web, event: &str) {
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": [event], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
}

#[tokio::test]
async fn a_drill_is_done_with_its_fifth_step() {
    let admin = Admin::new("drill").await;
    let fresh = admin.ask("GET", "/drill", Value::Null).await.body;
    assert_eq!(fresh["every_days"], 180);
    assert_eq!(fresh["last_at"], Value::Null);
    assert_eq!(fresh["done"], json!([]));
    let due = fresh["due_at"].as_i64().unwrap() * 1000;
    assert!(
        (due - now_ms() - 180 * DAY).abs() < 10 * 60 * 1000,
        "not right away"
    );

    // What the server looks at itself is not there, and the key is not taken on trust.
    for step in ["copy", "restore"] {
        let refused = admin.step(step, false).await;
        assert_eq!((refused.status, refused.code()), (409, "drill"), "{step}");
    }
    for skipped in [false, true] {
        assert_eq!(admin.step("key", skipped).await.status, 422);
    }
    let copy = admin.step("copy", true).await.body;
    assert_eq!(
        (&copy["done"], &copy["skipped"]),
        (&json!(["copy"]), &json!(["copy"]))
    );

    // A trial that went well, but not an old one.
    let app = &admin.server.app;
    let job = add_job(&app.store, 1).await;
    sqlx::query(
        "INSERT INTO trials (job_id, outcome, untried_times, finished_ms, sealed)
         VALUES (?, 'good', 0, ?, x'')",
    )
    .bind(job.job)
    .bind(now_ms() - 31 * DAY)
    .execute(&app.store.pool())
    .await
    .unwrap();
    assert_eq!(admin.step("restore", false).await.status, 409);
    set(app, "UPDATE trials SET finished_ms = ?", now_ms() - DAY).await;
    assert_eq!(admin.step("restore", false).await.status, 200);
    admin.step("sheet", false).await;
    let four = admin.step("stick", false).await.body;
    assert_eq!(four["done"], json!(["copy", "restore", "stick", "sheet"]));
    assert_eq!(four["skipped"], json!(["copy"]));
    assert_eq!(four["last_at"], Value::Null);

    let key = app.store.recovery_key().to_lowercase().replace('-', " ");
    let done = admin.key(&key).await;
    assert_eq!(done.status, 200, "{}", done.text);
    assert_eq!(done.body["done"], json!([]));
    assert!(done.body["last_at"].is_i64());
    let activity = admin.ask("GET", "/activity", Value::Null).await;
    assert_eq!(activity.text.matches("drill_done").count(), 1);
    admin.server.stop().await;
}

#[tokio::test]
async fn an_old_step_counts_no_more() {
    let admin = Admin::new("drill-old").await;
    for step in ["copy", "restore", "stick", "sheet"] {
        admin.step(step, true).await;
    }
    let app = &admin.server.app;
    set(
        app,
        "UPDATE drill_steps SET done_ms = ? WHERE step = 'stick'",
        now_ms() - 31 * DAY,
    )
    .await;
    let key = app.store.recovery_key();
    let after = admin.key(&key).await.body;
    assert_eq!(after["done"], json!(["key", "copy", "restore", "sheet"]));
    assert_eq!(after["last_at"], Value::Null);
    admin.server.stop().await;
}

#[tokio::test]
async fn a_wrong_key_is_refused_and_guessing_is_slowed_down() {
    let admin = Admin::new("drill-key").await;
    let app = &admin.server.app;
    let right = app.store.recovery_key();
    // The right one never counts as a guess.
    for _ in 0..12 {
        assert_eq!(admin.key(&right).await.status, 200);
    }
    for _ in 0..10 {
        let wrong = admin.key("HBK1-0000").await;
        assert_eq!((wrong.status, wrong.code()), (403, "wrong_key"));
        assert!(!wrong.text.contains("0000"));
    }
    let slowed = admin.key(&right).await;
    assert_eq!((slowed.status, slowed.code()), (429, "too_many_attempts"));
    assert!(slowed.header("retry-after").is_some());
    // Signing in is not touched by it.
    assert_eq!(admin.server.log_in(common::PASSWORD).await.status, 200);
    admin.server.stop().await;
}

#[tokio::test]
async fn the_reminder_comes_when_it_is_due() {
    let admin = Admin::new("drill-due").await;
    let app = &admin.server.app;
    for days in [29, 731] {
        let refused = admin.ask("PUT", "/drill", json!({ "every_days": days }));
        assert_eq!(refused.await.status, 422, "{days}");
    }
    let web = Web::start().await;
    listen(app, &web, "drill_due").await;
    assert!(round(app, &web, now_ms()).await.is_empty());
    set(
        app,
        "UPDATE drill_state SET since_ms = ?",
        now_ms() - 181 * DAY,
    )
    .await;
    let due = [("drill_due".to_owned(), false)];
    assert_eq!(round(app, &web, now_ms()).await, due);
    assert!(round(app, &web, now_ms()).await.is_empty());
    // More days are no finished drill.
    admin
        .ask("PUT", "/drill", json!({ "every_days": 365 }))
        .await;
    assert!(round(app, &web, now_ms()).await.is_empty());
    admin
        .ask("PUT", "/drill", json!({ "every_days": 30 }))
        .await;
    assert_eq!(round(app, &web, now_ms()).await, due);
    for step in ["copy", "restore", "stick", "sheet"] {
        admin.step(step, true).await;
    }
    admin.key(&app.store.recovery_key()).await;
    let over = [("drill_due".to_owned(), true)];
    assert_eq!(round(app, &web, now_ms()).await, over);

    // Turned off and on again long after, it does not come at once.
    let off = admin.ask("PUT", "/drill", json!({ "every_days": null }));
    assert_eq!(off.await.body["due_at"], Value::Null);
    set(app, "UPDATE drill_state SET since_ms = ?, last_ms = 1", 1).await;
    assert!(round(app, &web, now_ms()).await.is_empty());
    admin
        .ask("PUT", "/drill", json!({ "every_days": 30 }))
        .await;
    assert!(round(app, &web, now_ms()).await.is_empty());
    admin.server.stop().await;
}

/// Stands in for GitHub.
struct Releases {
    url: String,
    asked: Arc<AtomicUsize>,
    answer: Arc<Mutex<(StatusCode, String)>>,
    headers: Arc<Mutex<HeaderMap>>,
}

impl Releases {
    async fn start() -> Self {
        let asked = Arc::new(AtomicUsize::new(0));
        let answer = Arc::new(Mutex::new((StatusCode::OK, String::new())));
        let headers = Arc::new(Mutex::new(HeaderMap::new()));
        let shared = (asked.clone(), answer.clone(), headers.clone());
        type Shared = (
            Arc<AtomicUsize>,
            Arc<Mutex<(StatusCode, String)>>,
            Arc<Mutex<HeaderMap>>,
        );
        let router = Router::new()
            .fallback(
                |State((asked, answer, headers)): State<Shared>, got: HeaderMap| async move {
                    asked.fetch_add(1, Ordering::SeqCst);
                    *headers.lock().unwrap() = got;
                    let answer = answer.lock().unwrap().clone();
                    answer.into_response()
                },
            )
            .with_state(shared);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/latest", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self {
            url,
            asked,
            answer,
            headers,
        }
    }

    fn answer(&self, status: u16, body: Value) {
        let status = StatusCode::from_u16(status).unwrap();
        *self.answer.lock().unwrap() = (status, body.to_string());
    }

    fn asked(&self) -> usize {
        self.asked.swap(0, Ordering::SeqCst)
    }
}

async fn app_asking(folders: &Folders, releases: &Releases) -> App {
    let mut app = Arc::into_inner(app(folders).await).unwrap();
    app.server_update.releases = releases.url.clone();
    app
}

#[tokio::test]
async fn the_server_asks_only_when_it_may_and_once_a_day() {
    let folders = Folders::new("server-update");
    let releases = Releases::start().await;
    let app = app_asking(&folders, &releases).await;
    let updates = &app.server_update;
    releases.answer(
        200,
        json!({ "tag_name": "v999.1.2", "name": "Hangar Backup 999.1.2-7" }),
    );
    let now = now_ms();
    let look = async |now| updates.look(&app.outgoing, now).await;
    look(now).await.unwrap();
    assert_eq!(releases.asked(), 0, "off");
    assert!(!updates.status().await.unwrap().looks);

    updates.save(true).await.unwrap();
    look(now).await.unwrap();
    assert_eq!(releases.asked(), 1);
    let agent = releases.headers.lock().unwrap()["user-agent"].clone();
    assert_eq!(agent, "hangar-backup", "nothing about this server");
    let status = updates.status().await.unwrap();
    assert_eq!(status.newer.as_deref(), Some("999.1.2"));
    assert_eq!(status.build, Some(7));
    assert_eq!(status.checked_at, Some(now / 1000));

    // Neither later that day nor after turning it off and on again.
    updates.save(false).await.unwrap();
    let status = updates.status().await.unwrap();
    assert_eq!((status.newer, status.build), (None, None));
    updates.save(true).await.unwrap();
    look(now + DAY - 1).await.unwrap();
    assert_eq!(releases.asked(), 0);
    // A failure costs no second question either, and what was found stays.
    releases.answer(500, json!({}));
    assert!(look(now + DAY).await.is_err());
    look(now + DAY + 60_000).await.unwrap();
    assert_eq!(releases.asked(), 1);
    let status = updates.status().await.unwrap();
    assert!(status.failed);
    assert_eq!(status.checked_at, Some((now + DAY) / 1000));
    assert_eq!(status.newer.as_deref(), Some("999.1.2"));
    assert_eq!(status.build, Some(7));
    // The clock was wrong and is set back.
    releases.answer(200, json!({ "tag_name": format!("v{VERSION}") }));
    look(now).await.unwrap();
    assert_eq!(releases.asked(), 1);
    let status = updates.status().await.unwrap();
    assert_eq!((status.failed, status.newer), (false, None));
    // A build belongs to its version only.
    releases.answer(200, json!({ "tag_name": "v999.1.3", "name": null }));
    look(now + DAY).await.unwrap();
    let status = updates.status().await.unwrap();
    assert_eq!(status.newer.as_deref(), Some("999.1.3"));
    assert_eq!(status.build, None);
}

#[tokio::test]
async fn a_question_broken_off_is_no_answer_and_soon_asked_again() {
    const MINUTE: i64 = 60 * 1000;
    let folders = Folders::new("server-update-broken-off");
    let releases = Releases::start().await;
    releases.answer(200, json!({ "tag_name": "v999.0.0" }));
    let mut app = app_asking(&folders, &releases).await;
    app.server_update.save(true).await.unwrap();
    let now = now_ms();
    // Takes the question and never answers; then the server is stopped.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    app.server_update.releases = format!("http://{}/latest", silent.local_addr().unwrap());
    {
        let look = app.server_update.look(&app.outgoing, now);
        tokio::pin!(look);
        tokio::select! {
            _ = &mut look => panic!("nobody answered"),
            taken = silent.accept() => drop(taken.unwrap()),
        }
        let status = app.server_update.status().await.unwrap();
        assert_eq!((status.checked_at, status.failed), (None, false));
    }

    app.server_update.releases = releases.url.clone();
    let updates = &app.server_update;
    for later in [0, 1, 15 * MINUTE - 1] {
        updates.look(&app.outgoing, now + later).await.unwrap();
    }
    assert_eq!(releases.asked(), 0, "a server that starts over and over");
    assert_eq!(updates.status().await.unwrap().checked_at, None);
    let again = now + 15 * MINUTE;
    updates.look(&app.outgoing, again).await.unwrap();
    assert_eq!(releases.asked(), 1);
    let status = updates.status().await.unwrap();
    assert_eq!(status.checked_at, Some(again / 1000));
    assert_eq!(status.newer.as_deref(), Some("999.0.0"));
    // Answered, it is once a day again.
    updates.look(&app.outgoing, again + DAY - 1).await.unwrap();
    assert_eq!(releases.asked(), 0);
}

#[tokio::test]
async fn an_answer_that_names_no_version_is_none() {
    let folders = Folders::new("server-update-answers");
    let releases = Releases::start().await;
    let app = app_asking(&folders, &releases).await;
    let updates = &app.server_update;
    updates.save(true).await.unwrap();
    let mut now = now_ms();
    for (status, body) in [
        (200, json!({ "tag_name": "v999.0.0<script>" })),
        (200, json!({ "tag_name": "v999.0.0", "prerelease": true })),
        (200, json!({ "tag_name": "v999.0.0", "draft": true })),
        (200, json!({ "message": "secret-of-others" })),
        (
            200,
            json!({ "tag_name": "v999.0.0", "body": "x".repeat(1024 * 1024) }),
        ),
        (302, json!({ "tag_name": "v999.0.0" })),
        (403, json!({ "tag_name": "v999.0.0" })),
    ] {
        releases.answer(status, body.clone());
        now += DAY;
        let failed = updates.look(&app.outgoing, now).await.unwrap_err();
        assert!(!failed.to_string().contains("secret-of-others"));
        let found = updates.status().await.unwrap();
        assert!(found.failed);
        assert_eq!(found.newer, None, "{status}");
    }
}

#[tokio::test]
async fn each_newer_version_is_told_once() {
    let folders = Folders::new("server-update-notices");
    let releases = Releases::start().await;
    let web = Web::start().await;
    let app = app_asking(&folders, &releases).await;
    listen(&app, &web, "server_update").await;
    let updates = &app.server_update;
    updates.save(true).await.unwrap();
    let mut now = now_ms();
    let told = [("server_update".to_owned(), false)];
    for version in ["v999.0.0", "v999.0.1"] {
        releases.answer(200, json!({ "tag_name": version }));
        updates.look(&app.outgoing, now).await.unwrap();
        assert_eq!(round(&app, &web, now).await, told, "{version}");
        assert!(round(&app, &web, now + 1000).await.is_empty());
        now += DAY;
    }
    // Not again after turning it off and on, and no word when the server is updated.
    updates.save(false).await.unwrap();
    assert!(round(&app, &web, now).await.is_empty());
    updates.save(true).await.unwrap();
    assert!(round(&app, &web, now).await.is_empty());
    releases.answer(200, json!({ "tag_name": VERSION }));
    updates.look(&app.outgoing, now).await.unwrap();
    assert!(round(&app, &web, now).await.is_empty());
}

#[tokio::test]
async fn turned_on_it_looks_right_away() {
    let releases = Releases::start().await;
    releases.answer(200, json!({ "tag_name": "v999.0.0" }));
    let url = releases.url.clone();
    let server = Server::start_changed("server-update-http", |app| {
        app.server_update.releases = url;
    });
    let admin = Admin::of(server.await).await;
    let off = admin.ask("GET", "/server-update", Value::Null).await.body;
    let nothing = json!({
        "looks": false, "checked_at": null, "failed": false, "newer": null, "build": null
    });
    assert_eq!(off, nothing);
    let on = admin
        .ask("PUT", "/server-update", json!({ "looks": true }))
        .await;
    assert_eq!((on.status, &on.body["looks"]), (200, &json!(true)));
    let mut newer = Value::Null;
    for _ in 0..200 {
        let status = admin.ask("GET", "/server-update", Value::Null).await;
        newer = status.body["newer"].clone();
        if !newer.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(newer, "999.0.0");
    assert_eq!(releases.asked(), 1);
    admin.server.stop().await;
}

#[tokio::test]
async fn the_look_of_a_computer_is_the_same_for_everybody() {
    let admin = Admin::new("look").await;
    let device = add_job(&admin.server.app.store, 1).await.device;
    let shown = async || {
        let devices = admin.ask("GET", "/devices", Value::Null).await.body;
        devices[0]["look"].clone()
    };
    let plain = json!({ "group": null, "icon": "computer", "color": "none", "position": 0 });
    assert_eq!(shown().await, plain);
    let path = format!("/devices/{device}/look");
    let look = json!({ "group": " Büro ", "icon": "laptop", "color": "teal", "position": -3 });
    assert_eq!(admin.ask("PUT", &path, look).await.status, 204);
    let look = json!({ "group": "Büro", "icon": "laptop", "color": "teal", "position": -3 });
    assert_eq!(shown().await, look);
    let (_, member) = admin.server.member(&admin.cookie, "Anna", &[device]).await;
    let hers = admin.server.get("/devices", &member).await.body;
    assert_eq!(hers[0]["look"], look);

    for group in ["", "  ", "a\nb", "a\u{202e}b", &"x".repeat(41)] {
        let refused = admin.ask("PUT", &path, json!({ "group": group })).await;
        assert_eq!((refused.status, refused.code()), (422, "look"), "{group:?}");
    }
    let colour = admin.ask("PUT", &path, json!({ "color": "pink" })).await;
    assert!((400..500).contains(&colour.status));
    let none = admin.ask("PUT", "/devices/99/look", json!({})).await;
    assert_eq!(none.status, 404);
    assert_eq!(shown().await, look);
    assert_eq!(admin.ask("PUT", &path, json!({})).await.status, 204);
    assert_eq!(shown().await, plain);
    admin.server.stop().await;
}

#[tokio::test]
async fn a_folder_that_is_no_path_is_not_called_a_restore() {
    let admin = Admin::new("browse-path").await;
    let device = add_job(&admin.server.app.store, 1).await.device;
    let path = format!("/devices/{device}/browse");
    for folder in ["home/me", "C:/Users"] {
        let refused = admin.ask("POST", &path, json!({ "path": folder })).await;
        assert_eq!((refused.status, refused.code()), (422, "paths"));
        let message = refused.body["message"].as_str().unwrap();
        assert!(message.contains("folder to look into"), "{message}");
    }
    admin.server.stop().await;
}
