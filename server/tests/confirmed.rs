//! What somebody can do who has a password without its code, or a session of the admin without the
//! password, and what the admin hears of it.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

mod common;
use common::fakes::Web;
use common::people::{app_code, now_ms, MEMBER_PASSWORD};
use common::*;
use hangar_backup_server::copy::SecondCopy;
use hangar_backup_server::store::copying::CopyFolder;

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

fn hook(web: &Web, path: &str) -> Value {
    json!({ "type": "webhook", "url": web.url(path) })
}

fn notices(channels: Value, events: Value) -> Value {
    json!({ "channels": channels, "events": events, "overdue_days": 5, "language": "en" })
}

/// With the password of the admin.
fn proven(mut body: Value) -> Value {
    body["password"] = json!(PASSWORD);
    body
}

/// The events a webhook got, with the member they name.
async fn told(server: &Server, web: &Web, at_ms: i64) -> Vec<(String, Value)> {
    server.app.notify(at_ms).await;
    let got = web.take().into_iter();
    got.map(|got| {
        let event = got.body["event"].as_str().unwrap().to_owned();
        (event, got.body["member_name"].clone())
    })
    .collect()
}

async fn deeds(server: &Server, cookie: &str, deed: &str) -> Vec<Value> {
    let list = server.get("/activity?limit=200", cookie).await.body;
    let mut list = list.as_array().unwrap().clone();
    list.retain(|entry| entry["deed"] == deed);
    list
}

/// Signs in from another address each time, as somebody with many of them does.
async fn from(server: &Server, address: u32, cookie: &str, body: &Value) -> Answer {
    let headers = format!(
        "x-hangar-backup: 1\r\nCookie: {cookie}\r\nContent-Type: application/json\r\n\
         X-Forwarded-For: 203.0.{}.{}\r\n",
        address / 250,
        address % 250 + 1
    );
    server
        .raw("POST", "/api/v1/login", &headers, &body.to_string())
        .await
}

#[tokio::test]
async fn a_known_password_buys_few_guesses_at_the_code_from_all_addresses_together() {
    let folder: PathBuf = root("confirmed-guess");
    let hold = Duration::from_millis(50);
    let server = Server::start_in(&folder, false, hold).await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["password_known"]));
    let saved = server
        .web("PUT", "/notices", &admin, proven(settings))
        .await;
    assert_eq!(saved.status, 204, "{}", saved.text);
    let (secret, codes) = server.turn_on(&admin, PASSWORD).await;
    let known = from(
        &server,
        900,
        "",
        &json!({ "password": PASSWORD, "code": codes[0] }),
    )
    .await;
    let known = known
        .head
        .lines()
        .find_map(|line| line.split_once("hangar_backup_browser="))
        .map(|(_, rest)| {
            let value = rest.split(';').next().unwrap();
            format!("hangar_backup_browser={value}")
        })
        .unwrap();

    let right = app_code(&secret, now_ms());
    let wrong = |n: u32| {
        let code = format!("{n:06}");
        json!({ "password": PASSWORD, "code": if code == right { "999999".to_owned() } else { code } })
    };
    let mut checked = 0;
    let mut last = 0;
    for n in 0..60 {
        let answer = from(&server, n, "", &wrong(n)).await;
        checked += u32::from(answer.status == 401);
        last = answer.status;
        if answer.status == 429 {
            assert_eq!(answer.code(), "code_paused");
            assert!(answer.header("retry-after").is_some());
        }
    }
    assert_eq!((checked, last), (5, 429), "of 60 guesses");

    // Not even with the right one, except from a browser that is known, or with a recovery code,
    // which nobody can guess.
    let good = json!({ "password": PASSWORD, "code": app_code(&secret, now_ms()) });
    assert_eq!(from(&server, 100, "", &good).await.status, 429);
    assert_eq!(from(&server, 101, &known, &good).await.status, 204);
    assert_eq!(from(&server, 102, "", &wrong(1)).await.status, 429, "still");

    // The admin hears of it once, and the entry says how many there were.
    assert_eq!(
        told(&server, &web, now_ms()).await,
        [("password_known".into(), json!("admin"))]
    );
    assert!(told(&server, &web, now_ms()).await.is_empty());
    let entries = deeds(&server, &admin, "code_missing").await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["count"], 5);

    // A restart is no fresh start.
    server.stop().await;
    let server = Server::start_in(&folder, false, hold).await;
    assert_eq!(from(&server, 200, "", &wrong(1)).await.status, 429);
    let recovery = json!({ "password": PASSWORD, "code": codes[1] });
    assert_eq!(from(&server, 201, "", &recovery).await.status, 204);
    server.stop().await;
}

/// The next step of whoever has only the password is no code at all.
#[tokio::test]
async fn a_right_password_that_no_code_follows_is_noted() {
    let server = Server::start("confirmed-abandoned").await;
    let admin = server.set_up().await;
    let (secret, _) = server.turn_on(&admin, PASSWORD).await;
    assert_eq!(server.log_in(PASSWORD).await.code(), "code_needed");
    let code = json!({ "password": PASSWORD, "code": app_code(&secret, now_ms()) });
    assert_eq!(server.post("/login", "", code).await.status, 204);
    server.app.notify(now_ms() + HOUR).await;
    assert!(deeds(&server, &admin, "code_missing").await.is_empty());

    assert_eq!(server.log_in(PASSWORD).await.code(), "code_needed");
    server.app.notify(now_ms()).await;
    let early = deeds(&server, &admin, "code_missing").await;
    assert!(early.is_empty(), "somebody may still look for the phone");
    server.app.notify(now_ms() + HOUR).await;
    server.app.notify(now_ms() + HOUR).await;
    let entries = deeds(&server, &admin, "code_missing").await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(
        (&entries[0]["role"], &entries[0]["count"]),
        (&json!("admin"), &Value::Null)
    );
    server.stop().await;
}

#[tokio::test]
async fn letting_somebody_in_needs_the_password() {
    let server = Server::start("confirmed-members").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["member_added"]));
    assert_eq!(
        server.web("PUT", "/notices", &admin, settings).await.status,
        204
    );
    let mut devices = Vec::new();
    for _ in 0..2 {
        let code = server.invite(&admin).await.code;
        let answer = server.agent("POST", "/enroll", "", enrollment(&code)).await;
        devices.push(answer.body["device_id"].as_i64().unwrap());
    }

    let anna = |devices: &[i64]| json!({ "name": "Anna", "devices": devices });
    let refused = server.post("/members", &admin, anna(&devices[..1])).await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    let mut wrong = anna(&devices[..1]);
    wrong["password"] = json!("a wrong guess");
    assert_eq!(server.post("/members", &admin, wrong).await.status, 403);
    // What is wrong with the rest is said before anybody types a password.
    let nameless = server
        .post("/members", &admin, json!({ "name": "", "devices": [] }))
        .await;
    assert_eq!((nameless.status, nameless.code()), (422, "member"));
    assert_eq!(server.get("/members", &admin).await.body, json!([]));
    let added = server
        .post("/members", &admin, proven(anna(&devices[..1])))
        .await;
    assert_eq!(added.status, 200, "{}", added.text);
    let id = added.body["member_id"].as_i64().unwrap();
    assert_eq!(
        told(&server, &web, now_ms()).await,
        [("member_added".into(), json!("Anna"))]
    );

    let path = format!("/members/{id}");
    let change = |body: Value| server.web("PUT", &path, &admin, body);
    assert_eq!(change(anna(&devices)).await.code(), "wrong_password");
    assert_eq!(change(proven(anna(&devices))).await.status, 204);
    // Less is no danger, and neither is another name.
    let fewer = json!({ "name": "Anna B", "devices": [devices[1]] });
    assert_eq!(change(fewer).await.status, 204);

    let invite = format!("{path}/invite");
    let refused = server
        .post(&invite, &admin, json!({ "password": "a wrong guess" }))
        .await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    let invited = server.post(&invite, &admin, proven(json!({}))).await;
    assert_eq!(invited.status, 200, "{}", invited.text);
    assert_eq!(
        told(&server, &web, now_ms()).await,
        [("member_added".into(), json!("Anna B"))]
    );
    server.stop().await;
}

/// The attack of the review: a stolen session has the second copy forget at once what it then
/// deletes, and nobody hears of it.
#[tokio::test]
async fn weakening_the_second_copy_needs_the_password_and_time() {
    let folder = root("confirmed-copy");
    std::fs::create_dir_all(folder.join("copy")).unwrap();
    let hold = Duration::from_millis(50);
    let server = Server::start_fully(&folder, true, None, hold, |app| {
        app.copy = SecondCopy::new(
            &app.store,
            Some(CopyFolder::new(folder.join("copy"), Vec::new())),
        );
    })
    .await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["copy_weakened"]));
    assert_eq!(
        server.web("PUT", "/notices", &admin, settings).await.status,
        204
    );
    let settings =
        |target: Value, days: u32| json!({ "target": target, "keep_deleted_days": days });
    let there = json!({ "type": "folder" });
    let save = |body: Value| server.web("PUT", "/copy", &admin, body);
    assert_eq!(
        save(settings(there.clone(), 30)).await.status,
        204,
        "a new one"
    );
    assert_eq!(
        save(settings(there.clone(), 40)).await.status,
        204,
        "longer"
    );
    assert!(told(&server, &web, now_ms()).await.is_empty());
    assert_eq!(deeds(&server, &admin, "copy_changed").await.len(), 2);

    for weaker in [settings(there.clone(), 0), settings(Value::Null, 40)] {
        let refused = save(weaker).await;
        assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    }
    let kept = server.get("/copy", &admin).await.body;
    assert_eq!(kept["settings"], settings(there.clone(), 40));
    assert_eq!(kept["lowering"], Value::Null);

    assert_eq!(save(proven(settings(there.clone(), 0))).await.status, 204);
    let shown = server.get("/copy", &admin).await.body;
    assert_eq!(shown["settings"]["keep_deleted_days"], 0);
    assert_eq!(shown["lowering"]["days"], 40, "until then");
    let from = shown["lowering"]["from"].as_i64().unwrap() * 1000;
    assert!((from - now_ms() - 40 * DAY).abs() < 60_000, "{from}");
    assert_eq!(
        server
            .app
            .copy
            .days_in_force(now_ms() + 39 * DAY)
            .await
            .unwrap(),
        40
    );
    assert_eq!(
        server
            .app
            .copy
            .days_in_force(now_ms() + 41 * DAY)
            .await
            .unwrap(),
        0
    );
    assert_eq!(save(proven(settings(Value::Null, 0))).await.status, 204);
    let events = told(&server, &web, now_ms()).await;
    assert_eq!(
        events,
        [("copy_weakened".into(), Value::Null)],
        "both in one round"
    );
    assert_eq!(deeds(&server, &admin, "copy_weakened").await.len(), 2);
    server.stop().await;
}

#[tokio::test]
async fn silencing_the_notices_needs_the_password() {
    let server = Server::start("confirmed-notices").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let save = |body: Value| server.web("PUT", "/notices", &admin, body);
    let both = json!(["disk_low", "backup_failed"]);
    let one = json!([hook(&web, "/one")]);
    let two = json!([hook(&web, "/one"), hook(&web, "/two")]);
    assert_eq!(save(notices(one.clone(), both.clone())).await.status, 204);
    assert_eq!(
        save(notices(two, both.clone())).await.status,
        204,
        "one more"
    );
    let mut other = notices(one.clone(), both.clone());
    assert_eq!(save(other.clone()).await.code(), "wrong_password", "gone");
    other["channels"] = json!([hook(&web, "/one"), hook(&web, "/three")]);
    assert_eq!(save(other).await.code(), "wrong_password", "elsewhere");
    let fewer = notices(
        json!([hook(&web, "/one"), hook(&web, "/two")]),
        json!(["disk_low"]),
    );
    assert_eq!(save(fewer).await.code(), "wrong_password", "an event less");
    assert_eq!(save(proven(notices(one, both))).await.status, 204);
    let events = told(&server, &web, now_ms()).await;
    assert_eq!(
        events,
        [("notices_changed".into(), Value::Null)],
        "the last word"
    );
    server.stop().await;
}

/// Each of these takes some protection away and needs no password, so it is written down.
#[tokio::test]
async fn whatever_weakens_the_backups_stands_in_the_activity() {
    let server = Server::start("confirmed-activity").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["backups_deleted"]));
    assert_eq!(
        server.web("PUT", "/notices", &admin, settings).await.status,
        204
    );
    let store = &server.app.store;
    let job = backups::add_job(store, 1).await;
    let run = backups::back_up(store, job, &[b"one"]).await;
    let last = backups::back_up(store, job, &[b"two"]).await;
    sqlx::query("UPDATE devices SET features = 'pause'")
        .execute(&store.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO alarms (run_id, changed, removed, total, raised_ms) VALUES (?, 1, 1, 2, 1)",
    )
    .bind(last)
    .execute(&store.pool())
    .await
    .unwrap();
    let put = async |method: &str, path: String, body: Value| {
        let answer = server.web(method, &path, &admin, body).await;
        assert!(
            answer.status < 300,
            "{path}: {} {}",
            answer.status,
            answer.text
        );
    };
    let settings = |days: u32, enabled: bool| {
        json!({
            "name": "Documents", "enabled": enabled, "method": "incremental", "paths": ["/"],
            "excludes": [], "schedules": [], "retention": { "keep_last": null, "keep_days": days }
        })
    };
    let (path, device) = (
        format!("/jobs/{}", job.job),
        format!("/devices/{}", job.device),
    );
    // From "everything" to some days, then to more, which is no loss.
    put("PUT", path.clone(), settings(30, true)).await;
    put("PUT", path.clone(), settings(60, true)).await;
    put("PUT", path, settings(60, false)).await;
    put("PUT", format!("{device}/pause"), json!({ "minutes": null })).await;
    put(
        "PUT",
        format!("{device}/quota"),
        json!({ "bytes": 10_000_000_000_u64 }),
    )
    .await;
    put("PUT", "/check".to_owned(), json!({ "every_days": null })).await;
    put("POST", format!("/alarms/{last}/dismiss"), Value::Null).await;
    put(
        "PUT",
        format!("/snapshots/{run}/keep"),
        json!({ "label": "x" }),
    )
    .await;
    put("DELETE", format!("/snapshots/{run}/keep"), Value::Null).await;
    for (deed, about) in [
        ("retention_shortened", json!("Documents")),
        ("job_off", json!("Documents")),
        ("device_paused", json!("d")),
        ("quota_set", json!("d")),
        ("check_changed", Value::Null),
        ("alarm_dismissed", json!("Documents")),
        ("backup_released", json!("d")),
    ] {
        let entries = deeds(&server, &admin, deed).await;
        assert_eq!(entries.len(), 1, "{deed}");
        assert_eq!(entries[0]["about"], about, "{deed}");
    }
    assert!(told(&server, &web, now_ms()).await.is_empty());

    // Deleting needs no password either, and is told at once.
    put("DELETE", format!("/snapshots/{run}"), Value::Null).await;
    server.app.notify(now_ms()).await;
    let got = web.take();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body["event"], "backups_deleted");
    assert_eq!(got[0].body["device_name"], "d");
    server.stop().await;
}

/// The ten characters are no use when everybody tries these first.
#[tokio::test]
async fn passwords_everybody_tries_first_are_refused() {
    let server = Server::start("confirmed-common").await;
    let code = server.app.admin.setup_code().unwrap();
    for common in [
        "Password123",
        "1234567890",
        "aaaaaaaaaaaa",
        "Hangar-Backup1",
        "qwertyuiop",
    ] {
        let body = json!({ "setup_code": code.as_str(), "password": common });
        let refused = server.post("/setup", "", body).await;
        assert_eq!(
            (refused.status, refused.code()),
            (422, "password_common"),
            "{common}"
        );
    }
    let admin = server.set_up().await;
    let (_, invite) = server.add_member(&admin, "Annemarie", &[]).await;
    let refused = server.join(&invite, "annemarie2024").await;
    assert_eq!(
        (refused.status, refused.code()),
        (422, "password_common"),
        "her name"
    );
    let joined = server.join(&invite, MEMBER_PASSWORD).await;
    assert_eq!(joined.status, 204, "the invite still works");
    for (cookie, old, new) in [
        (&admin, PASSWORD, "iloveyou123"),
        (&joined.cookie(), MEMBER_PASSWORD, "Annemarie!!"),
    ] {
        let body = json!({ "old": old, "new": new });
        let refused = server.post("/password", cookie, body).await;
        assert_eq!((refused.status, refused.code()), (422, "password_common"));
    }
    server.stop().await;
}

/// Whether a job is there is nobody's affair but its device's.
#[tokio::test]
async fn a_job_of_another_device_looks_like_none() {
    let server = Server::start("confirmed-job").await;
    let admin = server.set_up().await;
    let job = backups::add_job(&server.app.store, 1).await;
    let code = server.invite(&admin).await.code;
    let enrolled = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    let token = enrolled.body["token"].as_str().unwrap();
    let start = async |id: i64| {
        let body = json!({ "job_id": id, "kind": "full", "trigger": "manual" });
        server.agent("POST", "/runs", token, body).await
    };
    let (foreign, missing) = (start(job.job).await, start(9999).await);
    assert_eq!(foreign.status, 404);
    assert_eq!(
        (foreign.status, foreign.body),
        (missing.status, missing.body)
    );
    server.stop().await;
}

/// Only the head is sent: whoever announces too much hears of it at once.
#[tokio::test]
async fn a_body_that_is_announced_too_large_is_refused_unread() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let folder = root("confirmed-large");
    let server = Server::start_in(&folder, false, Duration::from_millis(50)).await;
    let mut stream = tokio::net::TcpStream::connect(server.address)
        .await
        .unwrap();
    let head = "POST /api/v1/login HTTP/1.1\r\nHost: x\r\nx-hangar-backup: 1\r\n\
                Content-Type: application/json\r\nContent-Length: 300000\r\n\r\n";
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut answer = vec![0; 1024];
    let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut answer));
    let read = read.await.expect("no answer before the body").unwrap();
    let answer = String::from_utf8_lossy(&answer[..read]).into_owned();
    assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    drop(stream);
    server.stop().await;
}
