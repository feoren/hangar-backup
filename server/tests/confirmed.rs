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
    assert_eq!(from(&server, 101, &known, &good).await.status, 200);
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
    assert_eq!(from(&server, 201, "", &recovery).await.status, 200);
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
    assert_eq!(server.post("/login", "", code).await.status, 200);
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
        server
            .web("PUT", "/notices", &admin, proven(settings))
            .await
            .status,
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
        server
            .web("PUT", "/notices", &admin, proven(settings))
            .await
            .status,
        204
    );
    let settings =
        |target: Value, days: u32| json!({ "target": target, "keep_deleted_days": days });
    let there = json!({ "type": "folder" });
    let save = |body: Value| server.web("PUT", "/copy", &admin, body);
    let first = settings(there.clone(), 30);
    assert_eq!(save(first.clone()).await.code(), "wrong_password", "new");
    assert_eq!(save(proven(first.clone())).await.status, 204);
    assert_eq!(save(first).await.status, 204, "the same again");
    // Longer cannot be taken back until the days have passed: so nobody fills the place for a year.
    let longer = settings(there.clone(), 40);
    assert_eq!(save(longer.clone()).await.code(), "wrong_password");
    assert_eq!(save(proven(longer)).await.status, 204);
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
    for more in [&one, &two] {
        let more = notices(more.clone(), both.clone());
        let refused = save(more.clone()).await;
        assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
        assert_eq!(save(proven(more.clone())).await.status, 204, "one more");
        assert_eq!(save(more).await.status, 204, "the same again");
    }
    let mut later = notices(two.clone(), both.clone());
    later["overdue_days"] = json!(90);
    assert_eq!(save(later).await.code(), "wrong_password", "much later");
    let mut weekly = notices(two.clone(), both.clone());
    weekly["weekly"] = json!({ "weekday": 1, "hour": 8, "offset_minutes": 0 });
    assert_eq!(save(weekly).await.status, 204, "a report more");
    let without = notices(two, both.clone());
    assert_eq!(save(without).await.code(), "wrong_password", "none");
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

/// What nobody hears of yet: a channel that is added later would not say that something is off.
#[tokio::test]
async fn an_event_about_protection_is_not_turned_off_before_there_is_a_channel() {
    let server = Server::start("confirmed-no-channel").await;
    let admin = server.set_up().await;
    let save = |body: Value| server.web("PUT", "/notices", &admin, body);
    let mut events = server.get("/notices", &admin).await.body["events"].clone();
    let without = |events: &Value, gone: &str| {
        let mut left = events.as_array().unwrap().clone();
        left.retain(|event| event != gone);
        json!(left)
    };
    for guarded in [
        "lock_raised",
        "lock_lowering",
        "rescue_code",
        "rescue_used",
        "password_known",
        "member_added",
        "backups_deleted",
        "copy_weakened",
        "backups_weakened",
        "member_access",
        "device_added",
        "trials_off",
        "passkey_added",
        "share_created",
    ] {
        let fewer = notices(json!([]), without(&events, guarded));
        let refused = save(fewer).await;
        assert_eq!(refused.code(), "wrong_password", "{guarded}");
    }
    assert!(deeds(&server, &admin, "notices_changed").await.is_empty());
    events = without(&events, "disk_low");
    let harmless = notices(json!([]), events.clone());
    assert_eq!(save(harmless).await.status, 204);
    let fewer = notices(json!([]), without(&events, "member_added"));
    assert_eq!(save(proven(fewer.clone())).await.status, 204);
    assert_eq!(save(fewer).await.status, 204, "it is off already");
    assert_eq!(save(notices(json!([]), events)).await.status, 204, "more");
    server.stop().await;
}

/// A stolen session would otherwise look around the network of the server: whether something answers
/// at an address, and what.
#[tokio::test]
async fn a_session_alone_has_the_server_talk_to_no_new_address() {
    let server = Server::start("confirmed-scan").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let test = |body: Value| server.post("/notices/test", &admin, body);
    let events = json!(["backup_failed"]);
    let known = json!([hook(&web, "/known/address-with-a-secret")]);
    let saved = proven(notices(known.clone(), events.clone()));
    assert_eq!(
        server.web("PUT", "/notices", &admin, saved).await.status,
        204
    );

    let open = web.url("/found");
    let host_and_port = open.split('/').nth(2).unwrap();
    let port: u16 = host_and_port.rsplit(':').next().unwrap().parse().unwrap();
    let mail = json!({
        "type": "mail", "host": "127.0.0.1", "port": port, "security": "starttls", "user": null,
        "password": null, "from": "a@example.org", "to": ["b@example.org"]
    });
    let ntfy = json!({ "type": "ntfy", "url": web.url(""), "topic": "found", "token": null });
    let closed = json!({ "type": "webhook", "url": "http://127.0.0.1:1/" });
    let also = json!([known[0], hook(&web, "/found")]);
    for channels in [
        json!([hook(&web, "/found")]),
        also.clone(),
        json!([mail]),
        json!([ntfy]),
        json!([closed]),
    ] {
        let refused = test(notices(channels.clone(), events.clone())).await;
        assert_eq!(
            (refused.status, refused.code()),
            (403, "wrong_password"),
            "{channels}"
        );
    }
    let mut guess = notices(also.clone(), events.clone());
    guess["password"] = json!("a wrong guess");
    assert_eq!(test(guess).await.code(), "wrong_password");
    assert!(web.take().is_empty(), "nothing was sent anywhere");
    // What is wrong with the form is said before, without a word to anybody.
    let nowhere = json!([{ "type": "webhook", "url": "ftp://127.0.0.1/" }]);
    assert_eq!(test(notices(nowhere, events.clone())).await.status, 422);

    // The channels that are saved, as the web interface shows them.
    let shown = server.get("/notices", &admin).await.body;
    assert_ne!(shown["channels"], known, "the address is shortened");
    let tried = test(shown).await;
    assert_eq!(tried.body, json!({ "errors": [null] }), "{}", tried.text);
    assert_eq!(web.take().len(), 1);
    let tried = test(proven(notices(also.clone(), events.clone()))).await;
    assert_eq!(tried.body, json!({ "errors": [null, null] }));
    assert_eq!(web.take().len(), 2);

    // With the second factor on, the password alone is half of it.
    let (_, codes) = server.turn_on(&admin, PASSWORD).await;
    let mut both = proven(notices(also, events));
    let needed = test(both.clone()).await;
    assert_eq!((needed.status, needed.code()), (401, "code_needed"));
    assert!(web.take().is_empty());
    both["code"] = json!(codes[0]);
    assert_eq!(test(both).await.status, 200);
    assert_eq!(web.take().len(), 2);

    // The copy goes to its place by itself as soon as it is saved.
    let place = json!({
        "target": {
            "type": "s3", "endpoint": web.url("").trim_end_matches('/'), "region": "eu",
            "bucket": "copy", "prefix": "", "access_key": "one", "secret_key": "secret"
        },
        "keep_deleted_days": 30
    });
    let refused = server.web("PUT", "/copy", &admin, place).await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    let prepared = server.post("/copy/prepare", &admin, Value::Null).await;
    assert_eq!(prepared.code(), "copy_target", "there is still none");
    assert!(web.take().is_empty());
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
        server
            .web("PUT", "/notices", &admin, proven(settings))
            .await
            .status,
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
    let refused = server.web("PUT", &path, &admin, settings(30, true)).await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    assert!(deeds(&server, &admin, "retention_shortened")
        .await
        .is_empty());
    put("PUT", path.clone(), proven(settings(30, true))).await;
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

/// A session alone must not have the retention delete the backups, and what a job no longer holds is told.
#[tokio::test]
async fn a_weaker_job_or_computer_is_told() {
    let server = Server::start("confirmed-weaker").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["backups_weakened"]));
    let saved = server
        .web("PUT", "/notices", &admin, proven(settings))
        .await;
    assert_eq!(saved.status, 204, "{}", saved.text);
    let store = &server.app.store;
    let job = backups::add_job(store, 1).await;
    for content in [b"one", b"two"] {
        backups::back_up(store, job, &[content]).await;
    }
    let settings = |paths: Value, excludes: Value, keep_last: Value| {
        json!({
            "name": "Documents", "enabled": true, "method": "incremental", "paths": paths,
            "excludes": excludes, "schedules": [],
            "retention": { "keep_last": keep_last, "keep_days": null }
        })
    };
    let path = format!("/jobs/{}", job.job);
    let change = |body: Value| server.web("PUT", &path, &admin, body);
    let heard = async || -> Vec<(Value, Value)> {
        server.app.notify(now_ms()).await;
        let got = web.take().into_iter().map(|got| {
            assert_eq!(got.body["event"], "backups_weakened");
            (
                got.body["job_name"].clone(),
                got.body["device_name"].clone(),
            )
        });
        got.collect()
    };
    let of_job = [(json!("Documents"), Value::Null)];

    let all = json!(["/"]);
    let one = json!(1);
    let refused = change(settings(all.clone(), json!([]), one.clone())).await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    // What is wrong with the rest is said before anybody types a password.
    let nameless = change(settings(json!(["../x"]), json!([]), one.clone())).await;
    assert_eq!(nameless.status, 422, "{}", nameless.text);
    assert!(heard().await.is_empty());
    let shorter = settings(all.clone(), json!([]), one.clone());
    assert_eq!(change(proven(shorter)).await.status, 204);
    assert_eq!(heard().await, of_job);

    // More is no loss; less is an everyday change, but one that is told.
    for (paths, excludes, narrowed) in [
        (json!(["/", "/home"]), json!([]), false),
        (json!(["/"]), json!([]), false),
        (json!(["/"]), json!(["*"]), true),
        (json!(["/"]), json!([]), false),
        (json!(["/nothing"]), json!([]), true),
    ] {
        let before = deeds(&server, &admin, "job_narrowed").await.len();
        let changed = change(settings(paths.clone(), excludes, one.clone())).await;
        assert_eq!(changed.status, 204, "{}", changed.text);
        let noted = deeds(&server, &admin, "job_narrowed").await.len() - before;
        assert_eq!(noted, usize::from(narrowed), "{paths}");
        assert_eq!(heard().await.len(), usize::from(narrowed), "{paths}");
    }
    let mut off = settings(json!(["/nothing"]), json!([]), one);
    off["enabled"] = json!(false);
    assert_eq!(change(off).await.status, 204);
    assert_eq!(heard().await, of_job);

    let access = format!("/devices/{}/access", job.device);
    for _ in 0..2 {
        let ended = server.web("DELETE", &access, &admin, Value::Null).await;
        assert_eq!(ended.status, 204);
    }
    assert_eq!(heard().await, [(Value::Null, json!("d"))]);
    server.stop().await;
}

/// The program before a backup makes what is backed up, such as the export of a database, and a job
/// that rarely runs holds little of what is new.
#[tokio::test]
async fn a_job_without_its_program_or_much_rarer_is_told() {
    let server = Server::start("confirmed-rarer").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["backups_weakened"]));
    let saved = server
        .web("PUT", "/notices", &admin, proven(settings))
        .await;
    assert_eq!(saved.status, 204, "{}", saved.text);
    let store = &server.app.store;
    let job = backups::add_job(store, 1).await;
    sqlx::query("UPDATE devices SET features = 'hooks,drives'")
        .execute(&store.pool())
        .await
        .unwrap();
    let every_day = json!([0, 1, 2, 3, 4, 5, 6]);
    let settings = |days: &Value, before: Value, after: Value, on_connect: Value| {
        json!({
            "name": "Documents", "enabled": true, "method": "incremental", "paths": ["/"],
            "excludes": [], "retention": { "keep_last": null, "keep_days": null },
            "schedules": [{ "kind": "incremental", "weekdays": days, "minute": 60 }],
            "hooks": { "before": before, "after": after }, "on_connect": on_connect
        })
    };
    let drive = |volume: &str, hours: u16| json!({ "volume": volume, "every_hours": hours });
    let none = Value::Null;
    let export = json!("export-secret-name");
    let path = format!("/jobs/{}", job.job);
    for (step, settings, told) in [
        (
            "set up",
            settings(&every_day, export.clone(), json!("tidy"), drive("a", 24)),
            false,
        ),
        (
            "nothing",
            settings(&every_day, export.clone(), json!("tidy"), drive("a", 24)),
            false,
        ),
        (
            "another",
            settings(&every_day, json!("other"), json!("tidy"), drive("a", 24)),
            true,
        ),
        (
            "gone",
            settings(&every_day, none.clone(), json!("tidy"), drive("a", 24)),
            true,
        ),
        (
            "after",
            settings(&every_day, none.clone(), none.clone(), drive("a", 24)),
            true,
        ),
        (
            "one more",
            settings(&every_day, export, none.clone(), drive("a", 24)),
            false,
        ),
        (
            "away",
            settings(&every_day, json!("other"), none.clone(), drive("a", 24)),
            true,
        ),
        (
            "a bit rarer",
            settings(&every_day, json!("other"), none.clone(), drive("a", 47)),
            false,
        ),
        (
            "much rarer",
            settings(&every_day, json!("other"), none.clone(), drive("a", 94)),
            true,
        ),
        (
            "another drive",
            settings(&every_day, json!("other"), none.clone(), drive("b", 94)),
            true,
        ),
        (
            "no drive",
            settings(&every_day, json!("other"), none.clone(), none.clone()),
            true,
        ),
        (
            "once a week",
            settings(&json!([0]), json!("other"), none.clone(), none.clone()),
            true,
        ),
        (
            "more often",
            settings(&json!([0, 3]), json!("other"), none.clone(), none.clone()),
            false,
        ),
        (
            "other days",
            settings(&json!([1, 4]), json!("other"), none.clone(), none),
            false,
        ),
    ] {
        let before = deeds(&server, &admin, "job_narrowed").await.len();
        let changed = server.web("PUT", &path, &admin, settings).await;
        assert_eq!(changed.status, 204, "{step}: {}", changed.text);
        let noted = deeds(&server, &admin, "job_narrowed").await;
        assert_eq!(noted.len() - before, usize::from(told), "{step}");
        server.app.notify(now_ms()).await;
        let got = web.take();
        assert_eq!(got.len(), usize::from(told), "{step}");
        // Neither the notice nor the activity names a program.
        let said = got.iter().map(|got| got.body.to_string());
        let said = said.collect::<String>() + &json!(noted).to_string();
        assert!(
            !said.contains("secret-name") && !said.contains("tidy"),
            "{said}"
        );
    }
    server.stop().await;
}

/// With a session alone somebody connects a computer of theirs, turns off what would show that the
/// backups are of no use, and has the old ones go.
#[tokio::test]
async fn a_new_computer_and_trials_turned_off_stand_in_the_activity() {
    let server = Server::start("confirmed-quiet").await;
    let admin = server.set_up().await;
    let count = async |deed: &str| deeds(&server, &admin, deed).await.len();

    let code = server.invite(&admin).await.code;
    assert_eq!(count("device_invited").await, 1);
    assert_eq!(count("device_added").await, 0);
    let wrong = server
        .agent("POST", "/enroll", "", enrollment("nothing"))
        .await;
    assert_eq!(wrong.status, 403);
    assert_eq!(count("device_added").await, 0);
    let added = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    assert_eq!(added.status, 200, "{}", added.text);
    let entries = deeds(&server, &admin, "device_added").await;
    assert_eq!(entries.len(), 1);
    let name = server.get("/devices", &admin).await.body[0]["name"].clone();
    assert_eq!(entries[0]["about"], name);

    let trials = async |days: Value| {
        let body = json!({ "every_days": days });
        assert_eq!(server.web("PUT", "/trials", &admin, body).await.status, 204);
        (count("trials_changed").await, count("trials_off").await)
    };
    assert_eq!(trials(json!(7)).await, (0, 0), "as it was");
    assert_eq!(trials(json!(365)).await, (1, 0));
    assert_eq!(trials(Value::Null).await, (1, 1));
    assert_eq!(trials(Value::Null).await, (1, 1), "they are off already");
    assert_eq!(trials(json!(7)).await, (2, 1));

    let resume = async || {
        let answer = server.post("/retention/resume", &admin, Value::Null).await;
        assert_eq!(answer.status, 204, "{}", answer.text);
        count("retention_resumed").await
    };
    assert_eq!(resume().await, 0, "nothing was held");
    sqlx::query("INSERT INTO meta (key, value) VALUES ('retention_held', x'01')")
        .execute(&server.app.store.pool())
        .await
        .unwrap();
    assert_eq!(resume().await, 1);
    assert_eq!(resume().await, 1);
    server.stop().await;
}

#[tokio::test]
async fn a_new_computer_and_trials_turned_off_are_told() {
    let server = Server::start("confirmed-quiet-told").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let events = json!(["device_added", "trials_off"]);
    let settings = proven(notices(json!([hook(&web, "/a")]), events));
    let saved = server.web("PUT", "/notices", &admin, settings).await;
    assert_eq!(saved.status, 204, "{}", saved.text);
    let code = server.invite(&admin).await.code;
    assert!(told(&server, &web, now_ms()).await.is_empty(), "only asked");
    server.agent("POST", "/enroll", "", enrollment(&code)).await;
    server.app.notify(now_ms()).await;
    let got = web.take();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body["event"], "device_added");
    let name = server.get("/devices", &admin).await.body[0]["name"].clone();
    assert_eq!(got[0].body["device_name"], name);

    for days in [json!(30), Value::Null, Value::Null] {
        let body = json!({ "every_days": days });
        assert_eq!(server.web("PUT", "/trials", &admin, body).await.status, 204);
    }
    let off = [("trials_off".to_owned(), Value::Null)];
    assert_eq!(told(&server, &web, now_ms()).await, off);
    assert!(told(&server, &web, now_ms()).await.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn letting_a_locked_member_in_needs_the_password() {
    let server = Server::start("confirmed-unlock").await;
    let admin = server.set_up().await;
    let web = Web::start().await;
    let settings = notices(json!([hook(&web, "/a")]), json!(["member_access"]));
    let saved = server
        .web("PUT", "/notices", &admin, proven(settings))
        .await;
    assert_eq!(saved.status, 204, "{}", saved.text);
    let (id, anna) = server.member(&admin, "Anna", &[]).await;
    server.turn_on(&anna, MEMBER_PASSWORD).await;
    let lock = format!("/members/{id}/locked");
    let lock = |body: Value| server.web("PUT", &lock, &admin, body);
    assert_eq!(lock(json!({ "locked": false })).await.status, 204, "is not");
    assert_eq!(lock(json!({ "locked": true })).await.status, 204);
    let refused = lock(json!({ "locked": false })).await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    assert_eq!(
        server.get("/members", &admin).await.body[0]["state"],
        "locked"
    );
    let unlocked = lock(proven(json!({ "locked": false }))).await;
    assert_eq!(unlocked.status, 204, "{}", unlocked.text);
    let anna = [("member_access".to_owned(), json!("Anna"))];
    assert_eq!(told(&server, &web, now_ms()).await, anna);

    let factor = |id: i64| format!("/members/{id}/second-factor/disable");
    let wrong = json!({ "password": "a wrong guess" });
    let refused = server.post(&factor(id), &admin, wrong).await;
    assert_eq!((refused.status, refused.code()), (403, "wrong_password"));
    let needed = server.sign_in("Anna", MEMBER_PASSWORD).await;
    assert_eq!(needed.code(), "code_needed", "it is still on");
    let gone = factor(id + 1);
    let unknown = server.post(&gone, &admin, proven(json!({}))).await;
    assert_eq!(unknown.status, 404);
    for _ in 0..2 {
        let removed = server.post(&factor(id), &admin, proven(json!({}))).await;
        assert_eq!(removed.status, 204, "{}", removed.text);
    }
    assert_eq!(told(&server, &web, now_ms()).await, anna);
    assert_eq!(deeds(&server, &admin, "second_factor_off").await.len(), 1);

    // Their own is their own affair.
    server.turn_on(&admin, PASSWORD).await;
    let mine = json!({ "password": PASSWORD, "code": "000000" });
    assert_eq!(
        server
            .post("/second-factor/disable", &admin, mine)
            .await
            .code(),
        "code"
    );
    assert!(told(&server, &web, now_ms()).await.is_empty());
    server.stop().await;
}

/// Every change of a place that is there: with other keys it copies nothing any more.
#[tokio::test]
async fn other_keys_for_the_second_copy_need_the_password() {
    let server = Server::start("confirmed-keys").await;
    let admin = server.set_up().await;
    let settings = |access_key: &str, secret: &str, days: u32| {
        json!({
            "target": {
                "type": "s3", "endpoint": "https://s3.example.org", "region": "eu",
                "bucket": "copy", "prefix": "", "access_key": access_key, "secret_key": secret
            },
            "keep_deleted_days": days
        })
    };
    let save = |body: Value| server.web("PUT", "/copy", &admin, body);
    // Also after `rebuild-database`, which forgets how many days there were.
    for days in [0, 29, 30, 365] {
        let refused = save(settings("one", "secret", days)).await;
        assert_eq!(refused.code(), "wrong_password", "{days}");
    }
    let first = save(proven(settings("one", "secret", 30))).await;
    assert_eq!(first.status, 204, "{}", first.text);
    assert_eq!(save(settings("one", "********", 30)).await.status, 204);
    for (key, secret) in [("one", "another"), ("two", "secret")] {
        let other = settings(key, secret, 30);
        assert_eq!(save(other.clone()).await.code(), "wrong_password");
        assert_eq!(save(proven(other)).await.status, 204);
    }
    server.stop().await;
}

/// A recovery code that is none is as much a sign of a known password as no code at all.
#[tokio::test]
async fn a_right_password_with_a_wrong_recovery_code_is_noted() {
    let server = Server::start("confirmed-bogus").await;
    let admin = server.set_up().await;
    server.turn_on(&admin, PASSWORD).await;
    for n in 0..5 {
        let body = json!({ "password": PASSWORD, "code": format!("aaaa-bbbb-cccc-ddd{n}") });
        assert_eq!(from(&server, n, "", &body).await.code(), "code");
    }
    server.app.notify(now_ms() + HOUR).await;
    let entries = deeds(&server, &admin, "code_missing").await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["role"], "admin");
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
    assert_eq!(joined.status, 200, "the invite still works");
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
