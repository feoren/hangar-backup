//! What makes setting up easier (ADR 0007): what a device says is worth a backup, what takes most
//! room, and backups as soon as a drive is there.

use std::time::{Duration, Instant};

use hangar_backup_protocol::ease::LargeItem;
use hangar_backup_protocol::{ChunkRef, Entry, EntryKind, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::store::{NewRun, StoreError};
use serde_json::{json, Value};

mod common;
use common::backups::{folder as folder_at, *};
use common::{enrollment, folder_of, Answer, Server};

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;
const LONG: Duration = Duration::from_secs(60);

struct Setup {
    server: Server,
    cookie: String,
    token: String,
    device: i64,
}

impl Setup {
    async fn new(test: &str) -> Self {
        Self::on(test, "linux", |_| {}).await
    }

    async fn on(test: &str, platform: &str, change: impl FnOnce(&mut App)) -> Self {
        let server = Server::start_changed(test, change).await;
        let cookie = server.set_up().await;
        let mut body = enrollment(&server.invite(&cookie).await.code);
        body["platform"] = platform.into();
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

    async fn poll(&self, revision: i64, features: &str) -> Value {
        let path = format!("/poll?revision={revision}&agent_version=1&features={features}");
        let answer = self.server.agent("GET", &path, &self.token, Value::Null);
        answer.await.body
    }

    /// Answers the next order with this.
    async fn say(&self, result: Value) {
        for _ in 0..200 {
            let commands = self.poll(0, "folders").await["commands"].clone();
            let Some(command) = commands.get(0) else {
                continue;
            };
            assert_eq!(command["action"], "list_folders");
            let path = format!("/commands/{}/result", command["id"]);
            let sent = self.server.agent("POST", &path, &self.token, result).await;
            assert_eq!(sent.status, 204, "{}", sent.text);
            return;
        }
        panic!("no order came");
    }

    async fn job(&self, change: Value) -> Answer {
        let mut settings = json!({
            "name": "Files", "enabled": true, "method": "incremental", "paths": ["/home"],
            "excludes": [], "schedules": [],
            "retention": { "keep_last": null, "keep_days": null }
        });
        let settings_map = settings.as_object_mut().unwrap();
        settings_map.extend(change.as_object().unwrap().clone());
        let path = format!("/devices/{}/jobs", self.device);
        self.web("POST", &path, settings).await
    }

    async fn suggestions(&self) -> Value {
        let path = format!("/devices/{}/suggestions", self.device);
        let answer = self.web("GET", &path, Value::Null).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body
    }
}

fn known(kind: &str, path: &str) -> Value {
    json!({
        "kind": kind, "path": path, "user": "me",
        "exclude": ["*.docx", format!("{path}/**/cache2")]
    })
}

fn drive(path: &str) -> Value {
    json!({
        "path": path, "label": "Photos", "volume": "7a1b-22", "removable": true, "system": false,
        "size": 1000, "free": 10
    })
}

/// `covered` and `hidden` of what a device said, by the path.
fn marks(suggestions: &Value, list: &str) -> Vec<(String, bool, bool)> {
    let found = suggestions[list].as_array().unwrap().iter();
    found
        .map(|found| {
            (
                found["path"].as_str().unwrap().to_owned(),
                found["covered"].as_bool().unwrap(),
                found["hidden"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_device_says_what_is_worth_a_backup() {
    let test = "suggest";
    let change = |app: &mut App| app.browse_wait = Duration::from_millis(500);
    let setup = Setup::on(test, "linux", change).await;
    let path = format!("/devices/{}/suggestions", setup.device);
    let never = setup.web("GET", &path, Value::Null).await;
    assert_eq!((never.status, never.code()), (404, "never"));
    let ask = || setup.web("POST", &path, json!({}));
    let old = ask().await;
    assert_eq!((old.status, old.code()), (409, "unsupported"));
    setup.poll(-1, "folders").await;
    let shown = setup.web("GET", "/devices", Value::Null).await.body[0].clone();
    assert_eq!(
        (&shown["can_folders"], &shown["can_drives"]),
        (&json!(true), &json!(false))
    );
    let silent = ask().await;
    assert_eq!((silent.status, silent.code()), (504, "silent"));
    let unknown = setup.web("GET", "/devices/99/suggestions", Value::Null);
    let unknown = unknown.await;
    assert_eq!((unknown.status, unknown.code()), (404, "not_found"));

    let made = setup.job(json!({ "excludes": ["Pictures", "/home/me/Music/*"] }));
    assert_eq!(made.await.status, 200);
    setup
        .job(json!({ "enabled": false, "paths": ["/media"] }))
        .await;
    let said = json!({
        "result": "folders",
        "folders": [
            known("documents", "/home/me/Documents"),
            known("pictures", "/home/me/Pictures"),
            known("music", "/home/me/Music"),
            known("browser", "/home/me/.mozilla"),
            known("documents", "../outside"),
        ],
        "drives": [drive("/media/photos")]
    });
    let (asked, ()) = tokio::join!(ask(), setup.say(said));
    assert_eq!(asked.status, 200, "{}", asked.text);
    let of = |path: &str, covered: bool, hidden: bool| (path.to_owned(), covered, hidden);
    let folders = [
        of("/home/me/Documents", true, false),
        of("/home/me/Pictures", false, false),
        of("/home/me/Music", false, false),
        of("/home/me/.mozilla", true, false),
    ];
    assert_eq!(marks(&asked.body, "folders"), folders);
    assert_eq!(
        marks(&asked.body, "drives"),
        [of("/media/photos", false, false)]
    );
    let exclude = |index: usize| asked.body["folders"][index]["exclude"].clone();
    assert_eq!(exclude(0), json!([]));
    assert_eq!(exclude(3), json!(["/home/me/.mozilla/**/cache2"]));
    assert!(asked.body["seen_ms"].as_i64().unwrap() > 0);
    assert_eq!(setup.suggestions().await, asked.body);

    // Kept in the form the device named it, and compared with the jobs as they are now.
    let hidden = format!("{path}/hidden");
    let hide = |paths: Value| setup.web("PUT", &hidden, json!({ "hide": paths }));
    assert_eq!(
        hide(json!(["/home/me/Pictures", "/media/photos"]))
            .await
            .status,
        204
    );
    setup.job(json!({ "paths": ["/media"] })).await;
    let now = setup.suggestions().await;
    assert_eq!(
        marks(&now, "folders")[1],
        of("/home/me/Pictures", false, true)
    );
    assert_eq!(marks(&now, "drives"), [of("/media/photos", true, true)]);
    for wrong in [json!(["relative"]), json!(["/a/../b"]), json!(["C:/a"])] {
        let refused = hide(wrong).await;
        assert_eq!((refused.status, refused.code()), (422, "path"));
    }
    let many: Vec<String> = (0..1001).map(|index| format!("/{index}")).collect();
    assert_eq!(hide(json!(many)).await.code(), "path");
    // One of a drive that is not there just now stays hidden when others change, and only so many.
    let change = async |change: Value| setup.web("PUT", &hidden, change).await;
    let others = json!({ "hide": ["/media/elsewhere", "/x"], "show": ["/x", "/home/me/Pictures"] });
    assert_eq!(change(others).await.status, 204);
    let shown = setup.suggestions().await;
    assert!(!marks(&shown, "folders")[1].2);
    assert!(marks(&shown, "drives")[0].2);
    // Two are hidden by now.
    assert_eq!(hide(json!(many[..999])).await.code(), "path");
    assert_eq!(hide(json!(many[..998])).await.status, 204);
    assert_eq!(
        hide(json!(many[..998])).await.status,
        204,
        "no more than before"
    );
    let wrong = change(json!({ "show": ["relative"] })).await;
    assert_eq!((wrong.status, wrong.code()), (422, "path"));
    assert_eq!(change(json!({ "show": many[..998] })).await.status, 204);
    assert_eq!(
        change(json!({ "hide": ["/home/me/Pictures"] }))
            .await
            .status,
        204
    );
    let nobody = setup.web(
        "PUT",
        "/devices/99/suggestions/hidden",
        json!({ "hide": [] }),
    );
    assert_eq!(nobody.await.status, 404);

    // Whoever holds the database learns no name of it.
    let sealed: (Vec<u8>, Vec<u8>) = sqlx::query_as("SELECT sealed, hidden FROM suggestions")
        .fetch_one(&setup.server.app.store.pool())
        .await
        .unwrap();
    for bytes in [sealed.0, sealed.1] {
        assert!(!bytes.windows(8).any(|part| part == b"/home/me"));
    }
    // It stays when the server starts anew, and goes with the device.
    let Setup {
        server,
        cookie,
        device,
        ..
    } = setup;
    server.stop().await;
    let hold = Duration::from_millis(50);
    let server = Server::start_in(&folder_of(test), true, hold).await;
    let again = server.web("GET", &path, &cookie, Value::Null).await;
    assert_eq!(again.body, now);
    let one = format!("/devices/{device}");
    let gone = server.web("DELETE", &one, &cookie, Value::Null);
    assert_eq!(gone.await.status, 204);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM suggestions")
        .fetch_one(&server.app.store.pool())
        .await
        .unwrap();
    assert_eq!(left, 0);
    server.stop().await;
}

#[tokio::test]
async fn windows_hides_and_covers_in_any_case() {
    let setup = Setup::on("suggest-windows", "windows", |_| {}).await;
    setup.poll(-1, "folders").await;
    setup.job(json!({ "paths": ["c:/users"] })).await;
    let said = json!({
        "result": "folders", "folders": [known("documents", "C:/Users/me/Documents")],
        "drives": [drive("D:")]
    });
    let path = format!("/devices/{}/suggestions", setup.device);
    let (asked, ()) = tokio::join!(setup.web("POST", &path, json!({})), setup.say(said));
    assert_eq!(asked.status, 200, "{}", asked.text);
    let hidden = json!({ "hide": ["d:"] });
    let hide = setup.web("PUT", &format!("{path}/hidden"), hidden).await;
    assert_eq!(hide.status, 204, "{}", hide.text);
    let now = setup.suggestions().await;
    assert!(marks(&now, "folders")[0].1);
    assert!(marks(&now, "drives")[0].2);
    setup.server.stop().await;
}

#[tokio::test]
async fn the_server_asks_once_a_week_by_itself() {
    let folders = Folders::new("suggest-weekly");
    let app = app(&folders).await;
    let first = add_job(&app.store, 1).await.device;
    let second = add_job(&app.store, 2).await.device;
    let old = add_job(&app.store, 3).await.device;
    let there = |now: i64| {
        let pool = app.store.pool();
        async move {
            sqlx::query("UPDATE devices SET last_seen_ms = ?")
                .bind(now)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    sqlx::query("UPDATE devices SET features = iif(id = ?, 'trial_proof', 'trial_proof,folders')")
        .bind(old)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let now = 100 * DAY;
    assert_eq!(
        app.commands.next_to_ask(now).await.unwrap(),
        None,
        "nobody is there"
    );
    there(now).await;
    let next = |now: i64| {
        let app = &app;
        async move { app.commands.next_to_ask(now).await.unwrap() }
    };
    assert_eq!(next(now).await, Some(first));
    assert_eq!(next(now).await, Some(second));
    assert_eq!(next(now).await, None);
    // The first one answered, the second one did not.
    let kept = app
        .commands
        .keep_folders(first, Vec::new(), Vec::new(), now);
    kept.await.unwrap();
    let now = now + DAY;
    there(now).await;
    assert_eq!(next(now).await, Some(second));
    assert_eq!(next(now).await, None);
    let kept = app
        .commands
        .keep_folders(second, Vec::new(), Vec::new(), now);
    kept.await.unwrap();
    let now = now + 6 * DAY;
    there(now).await;
    assert_eq!(next(now).await, Some(first));
    assert_eq!(next(now).await, None);
    // The clock of the server went back: nobody waits for a day that is years away.
    let now = 10 * DAY;
    there(now).await;
    assert!(next(now).await.is_some() && next(now).await.is_some());
    assert_eq!(next(now).await, None);
    close(app).await;
}

#[tokio::test]
async fn nobody_has_to_press_for_the_weekly_question() {
    let change = |app: &mut App| app.housekeeping = Duration::from_millis(20);
    let setup = Setup::on("suggest-itself", "linux", change).await;
    setup.poll(-1, "folders").await;
    setup
        .say(json!({ "result": "folders", "folders": [], "drives": [drive("/media/x")] }))
        .await;
    let path = format!("/devices/{}/suggestions", setup.device);
    for _ in 0..200 {
        if setup.web("GET", &path, Value::Null).await.status == 200 {
            setup.server.stop().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("nothing was kept");
}

#[tokio::test]
async fn a_job_that_waits_for_a_drive_is_only_for_an_agent_that_can() {
    let setup = Setup::new("connect").await;
    let waits = json!({ "on_connect": { "volume": "7a1b-22", "every_hours": 12 } });
    let refused = setup.job(waits.clone()).await;
    assert_eq!((refused.status, refused.code()), (409, "unsupported"));
    let first = setup.poll(-1, "drives").await["config"].clone();
    let made = setup.job(waits.clone()).await;
    assert_eq!(made.status, 200, "{}", made.text);
    let shown = setup.web("GET", "/jobs", Value::Null).await.body[0].clone();
    assert_eq!(shown["on_connect"], waits["on_connect"]);
    let revision = |config: &Value| config["revision"].as_i64().unwrap();
    let config = setup.poll(revision(&first), "drives").await["config"].clone();
    assert_eq!(config["jobs"][0]["on_connect"], waits["on_connect"]);
    // An older version would not read the job at all. Its schedule goes on without the drive.
    let config = setup.poll(-1, "").await["config"].clone();
    assert_eq!(config["jobs"].as_array().unwrap().len(), 1);
    assert!(config["jobs"][0]
        .get("on_connect")
        .is_none_or(Value::is_null));
    // The new one again.
    let config = setup.poll(revision(&config), "drives").await["config"].clone();
    assert_eq!(config["jobs"][0]["on_connect"], waits["on_connect"]);
    setup.server.stop().await;
}

fn sized(path: &str, size: u64) -> Entry {
    let content = file(path, &[b"0123456789"]);
    let EntryKind::File { chunks, .. } = content.kind.clone() else {
        panic!();
    };
    let chunk: ChunkRef = chunks[0];
    let times = usize::try_from(size / 10).unwrap();
    Entry {
        kind: match content.kind {
            EntryKind::File { .. } => EntryKind::File {
                size,
                chunks: vec![chunk; times],
            },
            other => other,
        },
        ..content
    }
}

async fn list(app: &App, job: NewRun, pages: Vec<Vec<Entry>>) -> i64 {
    let run = start(&app.store, job).await;
    put(&app.store, run, b"0123456789").await.unwrap();
    let count = u32::try_from(pages.len()).unwrap();
    for (number, page) in (0..).zip(pages) {
        app.store.put_page(run, number, page).await.unwrap();
    }
    let finished = app.store.finish_run(run, end(RunState::Succeeded, count));
    finished.await.unwrap();
    run.run
}

fn item(path: &str, is_folder: bool, bytes: u64, files: u64) -> LargeItem {
    LargeItem {
        path: path.into(),
        is_folder,
        bytes,
        files,
    }
}

#[tokio::test]
async fn what_takes_most_room_comes_first() {
    let folders = Folders::new("large");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.paths', json(?))")
        .bind(r#"["/home/me", "/srv/one.iso", "/var"]"#)
        .execute(&app.store.pool())
        .await
        .unwrap();
    // One entry a page, so that every sum goes over the end of one.
    let pages = [
        folder_at("/home/me"),
        folder_at("/home/me/big"),
        sized("/home/me/big/a", 500),
        folder_at("/home/me/big/deep"),
        sized("/home/me/big/deep/b", 300),
        sized("/home/me/big.txt", 100),
        folder_at("/home/me/empty"),
        sized("/srv/one.iso", 200),
        folder_at("/var"),
        sized("/var/log", 900),
    ];
    let mut pages = pages.to_vec();
    pages.sort_by(|a, b| hangar_backup_protocol::compare_paths(&a.path, &b.path));
    let pages = pages.into_iter().map(|entry| vec![entry]).collect();
    let snapshot = list(&app, job, pages).await;
    let large = async |folder: Option<&str>| app.store.large(snapshot, folder, LONG).await;
    let all = large(None).await.unwrap().unwrap();
    assert_eq!((all.snapshot_id, all.total_bytes), (snapshot, 2000));
    let expected = [
        item("/var/log", false, 900, 1),
        item("/home/me/big", true, 800, 2),
        item("/srv/one.iso", false, 200, 1),
        item("/home/me/big.txt", false, 100, 1),
        item("/home/me/empty", true, 0, 0),
    ];
    assert_eq!(all.items, expected);
    let inside = large(Some("/home/me/big")).await.unwrap().unwrap();
    assert_eq!(inside.total_bytes, 800);
    let expected = [
        item("/home/me/big/a", false, 500, 1),
        item("/home/me/big/deep", true, 300, 1),
    ];
    assert_eq!(inside.items, expected);
    let empty = large(Some("/home/me/empty")).await.unwrap().unwrap();
    assert_eq!((empty.total_bytes, empty.items.len()), (0, 0));
    for path in [
        "/home/me/big.txt",
        "/home/me/bi",
        "/home",
        "/zzz",
        "",
        "/var/",
    ] {
        let error = large(Some(path)).await.unwrap_err();
        assert!(matches!(error, StoreError::NotListed), "{path}: {error}");
    }
    // The answer is remembered, but not beyond the backup.
    app.store.delete_snapshot(snapshot).await.unwrap();
    assert!(matches!(large(None).await, Err(StoreError::NoSnapshot(_))));
    close(app).await;
}

#[tokio::test]
async fn a_long_list_is_added_up_in_parts() {
    let folders = Folders::new("large-parts");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let mut pages = vec![vec![folder_at("/")]];
    for folder in 0..80 {
        let path = format!("/{folder:03}");
        pages.push(vec![folder_at(&path)]);
        for name in 0..3 {
            pages.push(vec![sized(&format!("{path}/{name}"), 10 * (folder + 1))]);
        }
    }
    let snapshot = list(&app, job, pages).await;
    let mut asked = 0;
    let large = loop {
        asked += 1;
        assert!(asked < 20, "it never ends");
        let large = app.store.large(snapshot, None, Duration::ZERO);
        if let Some(large) = large.await.unwrap() {
            break large;
        }
    };
    assert!(asked > 3, "{asked}");
    assert_eq!(large.items.len(), 50);
    assert_eq!(large.items[0], item("/079", true, 2400, 3));
    assert_eq!(large.items[49], item("/030", true, 930, 3));
    assert_eq!(large.total_bytes, 30 * (1..=80).sum::<u64>());
    // The second time it is there.
    let again = app.store.large(snapshot, None, Duration::ZERO);
    assert_eq!(again.await.unwrap(), Some(large));
    close(app).await;
}

#[tokio::test]
async fn the_web_interface_asks_for_large_folders() {
    let setup = Setup::new("large-http").await;
    let made = setup.job(json!({ "paths": ["/"] })).await.body;
    let id = made["id"].as_i64().unwrap();
    let ask = async |rest: &str| {
        let path = format!("/jobs/{id}/large{rest}");
        setup.web("GET", &path, Value::Null).await
    };
    let none = ask("").await;
    assert_eq!((none.status, none.code()), (409, "no_backup"));
    let new = NewRun {
        device: setup.device,
        job: id,
        kind: hangar_backup_protocol::BackupKind::Full,
        trigger: hangar_backup_protocol::Trigger::Manual,
    };
    back_up(&setup.server.app.store, new, &[b"old"]).await;
    let newest = back_up(&setup.server.app.store, new, &[b"content"]).await;
    let all = ask("").await;
    assert_eq!(all.status, 200, "{}", all.text);
    let expected = json!({
        "snapshot_id": newest, "total_bytes": 7,
        "items": [{ "path": "/home", "is_folder": true, "bytes": 7, "files": 1 }]
    });
    assert_eq!(all.body, expected);
    let inside = ask("?path=%2Fhome%2Fme").await.body;
    assert_eq!(inside["items"][0]["path"], "/home/me/00000.txt");
    let wrong = ask("?path=%2Fnowhere").await;
    assert_eq!((wrong.status, wrong.code()), (404, "not_found"));
    let nobody = setup.web("GET", "/jobs/99/large", Value::Null).await;
    assert_eq!(nobody.status, 404);
    let pages = Folders(folder_of("large-http")).files("pages");
    for page in pages {
        std::fs::write(page, b"broken").unwrap();
    }
    let damaged = ask("?path=%2Fhome").await;
    assert_eq!((damaged.status, damaged.code()), (410, "damaged"));
    setup.server.stop().await;
}

/// Not part of the suite, as it takes minutes to make the list:
/// `HANGAR_BACKUP_ENTRIES=2000000 cargo test --release --test setting_up -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement"]
async fn how_long_a_very_long_list_takes() {
    let entries = std::env::var("HANGAR_BACKUP_ENTRIES")
        .map_or(1_000_000, |entries| entries.parse::<usize>().unwrap());
    let folders = Folders::new("large-many");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let run = start(&app.store, job).await;
    put(&app.store, run, b"0123456789").await.unwrap();
    let mut page = vec![folder_at("/")];
    let mut number = 0;
    for index in 0..entries {
        if index % 100 == 0 {
            if page.len() > 1900 {
                let full = std::mem::take(&mut page);
                app.store.put_page(run, number, full).await.unwrap();
                number += 1;
            }
            page.push(folder_at(&format!("/a folder {:06}", index / 100)));
        }
        let path = format!(
            "/a folder {:06}/a file with some name {index:08}.jpg",
            index / 100
        );
        page.push(sized(&path, 10));
    }
    app.store.put_page(run, number, page).await.unwrap();
    let finished = app
        .store
        .finish_run(run, end(RunState::Succeeded, number + 1));
    finished.await.unwrap();
    let (begin, mut asked) = (Instant::now(), 0);
    let mut longest = Duration::ZERO;
    let large = loop {
        let one = Instant::now();
        asked += 1;
        let large = app
            .store
            .large(run.run, None, Duration::from_secs(20))
            .await;
        longest = longest.max(one.elapsed());
        if let Some(large) = large.unwrap() {
            break large;
        }
    };
    println!(
        "{entries} files on {} pages: {:?} in {asked} requests, the longest {longest:?}",
        number + 1,
        begin.elapsed()
    );
    assert_eq!(large.total_bytes, 10 * entries as u64);
    close(app).await;
}
