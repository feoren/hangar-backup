//! Whole disks and the boot stick (ADR 0005): the list of disks, the code, and the session that reads
//! the images of one computer and nothing else.

use std::time::Duration;

use hangar_backup_protocol::disk::{
    RescueKey, RESCUE_CODE_MS, RESCUE_HALF_BYTES, RESCUE_SESSION_MS,
};
use hangar_backup_protocol::image::{Block, ImagePage, ImagePart};
use hangar_backup_protocol::{BackupKind, ChunkId, RunState, Trigger};
use hangar_backup_server::admin::AdminError;
use hangar_backup_server::confirmed::Confirmed;
use hangar_backup_server::person::Person;
use hangar_backup_server::rescue::RescueError;
use hangar_backup_server::store::{NewRun, StoreError};
use serde_json::{json, Value};
use zeroize::Zeroizing;

mod common;
use common::backups::{age, back_up, end, put, start};
use common::people::now_ms;
use common::*;

const FEATURES: &str = "keep_both,image,disks";

struct Computer {
    id: i64,
    token: String,
    /// Of a whole disk.
    disk: NewRun,
    /// Of files.
    files: NewRun,
}

struct Setup {
    server: Server,
    cookie: String,
    own: Computer,
    other: Computer,
    /// Of the disk of `own`, oldest first.
    images: [i64; 2],
    foreign: i64,
    files: i64,
}

fn disk_settings(serial: &str) -> Value {
    json!({
        "name": "Whole disk", "enabled": true, "paths": [], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null },
        "image": { "source": "/dev/sda", "disk": { "serial": serial, "bytes": 1 << 30 } }
    })
}

async fn computer(server: &Server, cookie: &str, name: &str) -> Computer {
    let body = enrollment(&server.invite(cookie).await.code);
    let enrolled = server.agent("POST", "/enroll", "", body).await.body;
    let id = enrolled["device_id"].as_i64().unwrap();
    sqlx::query("UPDATE devices SET name = ?, features = ? WHERE id = ?")
        .bind(name)
        .bind(FEATURES)
        .bind(id)
        .execute(&server.app.store.pool())
        .await
        .unwrap();
    let files = json!({
        "name": "Files", "enabled": true, "paths": ["/"], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null }
    });
    let mut jobs = Vec::new();
    for settings in [disk_settings(name), files] {
        let path = format!("/devices/{id}/jobs");
        let made = server.post(&path, cookie, settings).await;
        assert_eq!(made.status, 200, "{}", made.text);
        jobs.push(NewRun {
            device: id,
            job: made.body["id"].as_i64().unwrap(),
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
        });
    }
    Computer {
        id,
        token: enrolled["token"].as_str().unwrap().to_owned(),
        disk: jobs[0],
        files: jobs[1],
    }
}

/// One image: each content is the first block of a part, on a page of its own.
async fn back_up_disk(server: &Server, job: NewRun, contents: &[&[u8]]) -> i64 {
    let store = &server.app.store;
    let run = start(store, job).await;
    let parts: Vec<ImagePart> = contents
        .iter()
        .map(|content| ImagePart {
            sector: None,
            len: content.len() as u64,
        })
        .collect();
    for (number, content) in contents.iter().enumerate() {
        put(store, run, content).await.unwrap();
        let page = ImagePage {
            page: number as u32,
            parts: parts.clone(),
            first: number as u64,
            blocks: vec![Block::Chunk(ChunkId::of(content))],
        };
        store.put_image_page(run, page).await.unwrap();
    }
    let ended = end(RunState::Succeeded, contents.len() as u32);
    store.finish_run(run, ended).await.unwrap();
    run.run
}

fn restored() -> Value {
    json!({
        "disk": { "serial": "New", "bytes": 1 << 30 },
        "outcome": { "result": "restored", "bytes": 6 }
    })
}

impl Setup {
    async fn new(test: &str) -> Self {
        Self::with(Server::start(test).await).await
    }

    async fn with(server: Server) -> Self {
        let cookie = server.set_up().await;
        let own = computer(&server, &cookie, "Own").await;
        let other = computer(&server, &cookie, "Other").await;
        let images = [
            back_up_disk(&server, own.disk, &[b"first", b"second"]).await,
            back_up_disk(&server, own.disk, &[b"first", b"third"]).await,
        ];
        let foreign = back_up_disk(&server, other.disk, &[b"secret"]).await;
        let files = back_up(&server.app.store, own.files, &[b"file"]).await;
        Self {
            server,
            cookie,
            own,
            other,
            images,
            foreign,
            files,
        }
    }

    async fn make(&self, device: i64) -> String {
        let answer = self.ask_code(device, json!({ "password": PASSWORD })).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body["code"].as_str().unwrap().to_owned()
    }

    async fn ask_code(&self, device: i64, body: Value) -> Answer {
        let path = format!("/devices/{device}/rescue");
        self.server.post(&path, &self.cookie, body).await
    }

    async fn end(&self, device: i64) -> Answer {
        let path = format!("/devices/{device}/rescue");
        let ended = self.server.web("DELETE", &path, &self.cookie, Value::Null);
        ended.await
    }

    /// As the stick asks: no cookie, no header of the web interface.
    async fn stick(&self, method: &str, path: &str, token: &str, body: Value) -> Answer {
        let headers =
            format!("Authorization: Bearer {token}\r\nContent-Type: application/json\r\n");
        let path = format!("/api/v1/rescue{path}");
        let server = &self.server;
        server.raw(method, &path, &headers, &body.to_string()).await
    }

    async fn read(&self, path: &str, token: &str) -> Answer {
        self.stick("GET", path, token, Value::Null).await
    }

    async fn begin(&self, code: &str) -> Answer {
        self.stick("POST", "/session", "", json!({ "code": code }))
            .await
    }

    /// The token of a new session.
    async fn open(&self, device: i64) -> String {
        let answer = self.begin(&self.make(device).await).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body["token"].as_str().unwrap().to_owned()
    }

    async fn blocks(&self, token: &str, snapshot: i64, page: u32) -> Answer {
        let path = format!("/images/{snapshot}/blocks?page={page}");
        self.read(&path, token).await
    }

    async fn chunk(&self, token: &str, snapshot: i64, page: u32, content: &[u8]) -> Answer {
        let id = ChunkId::of(content);
        let path = format!("/images/{snapshot}/chunks/{id}?page={page}");
        self.read(&path, token).await
    }

    async fn result(&self, token: &str, snapshot: i64, body: Value) -> Answer {
        let path = format!("/images/{snapshot}/result");
        self.stick("POST", &path, token, body).await
    }

    async fn get(&self, path: &str) -> Value {
        self.server.get(path, &self.cookie).await.body
    }

    /// What the list of what happened says about the stick, oldest first.
    async fn deeds(&self) -> Vec<String> {
        let found = self.get("/activity").await;
        let mut deeds: Vec<_> = found
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["deed"].as_str())
            .filter(|deed| deed.starts_with("rescue"))
            .map(str::to_owned)
            .collect();
        deeds.reverse();
        deeds
    }

    async fn sql(&self, statement: &'static str) {
        sqlx::query(statement)
            .execute(&self.server.app.store.pool())
            .await
            .unwrap();
    }

    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
            .fetch_one(&self.server.app.store.pool())
            .await
            .unwrap()
    }

    async fn delete(&self, snapshot: i64) -> Answer {
        let path = format!("/snapshots/{snapshot}");
        let deleted = self.server.web("DELETE", &path, &self.cookie, Value::Null);
        deleted.await
    }
}

fn says(answer: &Answer) -> (u16, &str) {
    (answer.status, answer.code())
}

#[tokio::test]
async fn the_device_lists_its_disks_while_the_admin_waits() {
    let server = Server::start_changed("disks", |app| {
        app.browse_wait = Duration::from_millis(400);
    })
    .await;
    let setup = Setup::with(server).await;
    let path = format!("/devices/{}/disks", setup.own.id);
    let ask = || setup.server.post(&path, &setup.cookie, Value::Null);
    let answer_with = async |result: Value, status: u16| {
        for _ in 0..100 {
            let path = format!("/poll?revision=99&agent_version=1&features={FEATURES}");
            let token = &setup.own.token;
            let poll = setup.server.agent("GET", &path, token, Value::Null).await;
            let command = &poll.body["commands"][0];
            if command.is_null() {
                continue;
            }
            assert_eq!(command["action"], "list_disks");
            let path = format!("/commands/{}/result", command["id"]);
            let sent = setup.server.agent("POST", &path, token, result).await;
            assert_eq!(sent.status, status, "{}", sent.text);
            return;
        }
        panic!("no command came");
    };
    let disk = |serial: &str, sector: u32| {
        json!({
            "path": "/dev/sda", "model": "Fast", "id": { "serial": serial, "bytes": 1 << 30 },
            "sector": sector, "removable": false, "system": true,
            "partitions": [{
                "number": 1, "offset": 1 << 20, "bytes": 1 << 29, "file_system": "ext4",
                "mounts": ["/"]
            }],
            "no_restore": "system"
        })
    };
    let good = json!({ "result": "disks", "disks": [disk("S1", 512)] });
    let (listed, ()) = tokio::join!(ask(), answer_with(good, 204));
    assert_eq!(listed.status, 200, "{}", listed.text);
    assert_eq!(listed.body, json!({ "disks": [disk("S1", 512)] }));

    // A disk nobody can recognize may not pass as one that can be backed up.
    let mut hidden = disk("S1", 512);
    hidden["model"] = json!("Fast\u{202E}kcab");
    for wrong in [
        vec![disk("", 512)],
        vec![disk("S1", 520)],
        vec![hidden],
        vec![disk("S1", 512), disk("S1", 512)],
    ] {
        let wrong = json!({ "result": "disks", "disks": wrong });
        let (silent, ()) = tokio::join!(ask(), answer_with(wrong, 422));
        assert_eq!(says(&silent), (504, "silent"));
    }
    let failed = json!({ "result": "failed", "message": "no rights to /dev/sda" });
    let (refused, ()) = tokio::join!(ask(), answer_with(failed, 204));
    assert_eq!(says(&refused), (409, "not_listed"));
    assert!(!refused.text.contains("/dev/sda"));

    let nobody = setup
        .server
        .post("/devices/99/disks", &setup.cookie, Value::Null);
    assert_eq!(says(&nobody.await), (404, "not_found"));
    assert_eq!(setup.get("/devices").await[0]["can_disks"], true);
    setup.sql("UPDATE devices SET features = 'image'").await;
    assert_eq!(setup.get("/devices").await[0]["can_disks"], false);
    assert_eq!(says(&ask().await), (409, "unsupported"));
}

#[tokio::test]
async fn a_code_needs_password_and_second_factor_and_is_kept_as_a_hash() {
    let setup = Setup::new("rescue-code").await;
    let own = setup.own.id;
    let wrong = setup.ask_code(own, json!({ "password": "wrong" })).await;
    assert_eq!(says(&wrong), (403, "wrong_password"));
    let none = setup.ask_code(own, json!({})).await;
    assert_eq!(none.status, 422);
    let right = json!({ "password": PASSWORD });
    assert_eq!(
        says(&setup.ask_code(99, right.clone()).await),
        (404, "not_found")
    );
    assert_eq!(setup.deeds().await, [""; 0], "nothing was made");

    let made = setup.ask_code(own, right.clone()).await;
    let code = made.body["code"].as_str().unwrap();
    let left = made.body["expires_ms"].as_i64().unwrap() - now_ms();
    assert!((RESCUE_CODE_MS - 60_000..=RESCUE_CODE_MS).contains(&left));
    // The server uses its own certificate, and the code names it.
    let key = RescueKey::read(code).unwrap();
    assert!(key.names(&setup.server.fingerprint));
    let (_, codes) = setup.server.turn_on(&setup.cookie, PASSWORD).await;
    let none = setup.ask_code(own, right).await;
    assert_eq!(says(&none), (401, "code_needed"));
    let wrong = json!({ "password": PASSWORD, "code": "000000" });
    assert_eq!(says(&setup.ask_code(own, wrong).await), (401, "code"));
    let both = json!({ "password": PASSWORD, "code": codes[0] });
    let both = setup.ask_code(own, both).await;
    assert_eq!(both.status, 200, "{}", both.text);

    // Guessing here is counted as at the sign-in.
    let mut last = 0;
    for _ in 0..20 {
        let guess = json!({ "password": "a guess" });
        last = setup.ask_code(own, guess).await.status;
        if last == 429 {
            break;
        }
    }
    assert_eq!(last, 429);

    // No file of the server holds the code that is open now.
    let code = both.body["code"].as_str().unwrap();
    let key = RescueKey::read(code).unwrap();
    let kept: Vec<u8> = sqlx::query_scalar("SELECT code_hash FROM rescue_codes")
        .fetch_one(&setup.server.app.store.pool())
        .await
        .unwrap();
    setup.server.stop().await;
    let mut hashes = 0;
    for (name, bytes) in common::backups::tree(&folder_of("rescue-code")) {
        let holds = |part: &[u8]| bytes.windows(part.len()).any(|found| found == part);
        for hidden in [code.as_bytes(), key.secret.as_slice()] {
            assert!(!holds(hidden), "{name}");
        }
        hashes += usize::from(holds(&kept));
    }
    assert!(hashes > 0, "the files were looked into");
}

#[tokio::test]
async fn a_code_names_the_certificate_only_when_it_is_the_servers_own() {
    let root = root("rescue-proxy");
    let hold = Duration::from_millis(50);
    let server = Server::start_with(&root, false, Some("https://backup.example"), hold).await;
    let setup = Setup::with(server).await;
    let code = setup.make(setup.own.id).await;
    assert_eq!(RescueKey::read(&code).unwrap().fingerprint, None);
    assert_eq!(setup.begin(&code).await.status, 200);
}

#[tokio::test]
async fn a_code_works_once_for_an_hour_and_no_guessing_keeps_a_right_one_out() {
    let setup = Setup::new("rescue-once").await;
    let own = setup.own.id;
    let code = setup.make(own).await;
    // As somebody types it.
    let typed = code.to_lowercase().replace('-', " ");
    let opened = setup.begin(&typed).await;
    assert_eq!(opened.status, 200, "{}", opened.text);
    assert_eq!(opened.body["device_name"], "Own");
    let left = opened.body["expires_ms"].as_i64().unwrap() - now_ms();
    assert!((RESCUE_SESSION_MS - 60_000..=RESCUE_SESSION_MS).contains(&left));
    assert_eq!(says(&setup.begin(&code).await), (403, "rescue_code"));

    let late = setup.make(own).await;
    setup.sql("UPDATE rescue_codes SET expires_ms = 1").await;
    assert_eq!(says(&setup.begin(&late).await), (403, "rescue_code"));
    let earlier = setup.make(own).await;
    let newer = setup.make(own).await;
    assert_eq!(says(&setup.begin(&earlier).await), (403, "rescue_code"));
    assert_eq!(setup.begin(&newer).await.status, 200);

    // One answer for all of them, and a brake of their own.
    let guess = RescueKey::new([7; RESCUE_HALF_BYTES], None).code();
    let mut answers = Vec::new();
    for typed in ["", "U", &guess].into_iter().cycle().take(20) {
        let answer = setup.begin(typed).await;
        answers.push(answer.status);
        if answer.status == 429 {
            break;
        }
        assert_eq!(says(&answer), (403, "rescue_code"), "{typed}");
    }
    assert_eq!(answers.last(), Some(&429));
    assert_eq!(setup.server.log_in("wrong").await.status, 403);
    let code = setup.make(own).await;
    assert_eq!(setup.begin(&code).await.status, 200);
    assert_eq!(setup.begin(&code).await.status, 429, "used is wrong");

    // Nor does guessing passwords.
    let code = setup.make(own).await;
    let mut last = 0;
    for _ in 0..20 {
        last = setup.server.log_in("wrong").await.status;
    }
    assert_eq!(last, 429);
    assert_eq!(setup.begin(&code).await.status, 200);
}

/// SQLite lets one write at a time, and nobody needs a password to guess here.
#[tokio::test]
async fn a_wrong_code_waits_for_nobody_who_writes() {
    let setup = Setup::new("rescue-guess").await;
    let pool = setup.server.app.store.pool();
    let writing = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let guess = RescueKey::new([7; RESCUE_HALF_BYTES], None).code();
    let answer = tokio::time::timeout(Duration::from_secs(2), setup.begin(&guess)).await;
    assert_eq!(says(&answer.expect("no wait")), (403, "rescue_code"));
    writing.rollback().await.unwrap();
}

/// Checking a password takes long. Whoever changes something in the meantime to keep somebody out
/// must not find a code, a lock period or the recovery key of theirs afterwards.
#[tokio::test]
async fn what_was_confirmed_counts_only_while_password_factor_and_session_stay() {
    let mut setup = Setup::new("rescue-race").await;
    let own = setup.own.id;
    let confirm = async |setup: &Setup, password: &str, code: Option<&str>| {
        let admin = &setup.server.app.admin;
        let (token, secret) = (token_of(&setup.cookie), secret_of(&setup.cookie));
        let session = admin
            .session_of_page(&[token], secret, now_ms())
            .await
            .unwrap();
        let claim = admin.claim_of(Person::Admin).await.unwrap();
        let password = Zeroizing::new(password.to_owned());
        let confirmed = admin.confirm_again(session, claim, password, code, now_ms());
        confirmed.await.unwrap()
    };
    let make = async |setup: &Setup, confirmed: &Confirmed| {
        let app = &setup.server.app;
        let made = app
            .rescue
            .make_code(&app.commands, confirmed, own, None, now_ms());
        made.await.map(drop)
    };
    let is_void = async |setup: &Setup, confirmed: Confirmed, why: &str| {
        let made = make(setup, &confirmed).await;
        assert!(matches!(made, Err(RescueError::Unconfirmed)), "{why}");
        let app = &setup.server.app;
        let locked = app.store.set_lock_confirmed(Some(30), &confirmed).await;
        assert!(matches!(locked, Err(StoreError::LockUnconfirmed)), "{why}");
        let shown = app.admin.require(&confirmed).await;
        assert!(matches!(shown, Err(AdminError::WrongPassword)), "{why}");
        assert_eq!(app.store.lock_status().await.unwrap().days, None);
        assert_eq!(setup.count("rescue_codes").await, 0, "{why}");
    };

    let earlier = confirm(&setup, PASSWORD, None).await;
    let new = "another good password";
    let body = json!({ "old": PASSWORD, "new": new });
    let changed = setup.server.post("/password", &setup.cookie, body).await;
    assert_eq!(changed.status, 204, "{}", changed.text);
    is_void(&setup, earlier, "another password").await;

    let earlier = confirm(&setup, new, None).await;
    let (_, codes) = setup.server.turn_on(&setup.cookie, new).await;
    is_void(&setup, earlier, "a second factor").await;

    let good = confirm(&setup, new, Some(&codes[0])).await;
    make(&setup, &good).await.unwrap();
    setup.sql("DELETE FROM rescue_codes").await;
    let out = setup.server.post("/logout", &setup.cookie, Value::Null);
    assert_eq!(out.await.status, 204);
    is_void(&setup, good, "signed out").await;

    // What was shown in one session is nothing in another.
    let body = json!({ "password": new, "code": codes[1] });
    setup.cookie = setup.server.web("POST", "/login", "", body).await.cookie();
    let good = confirm(&setup, new, Some(&codes[2])).await;
    make(&setup, &good).await.unwrap();
}

/// Each ends the stick for good, in the history as well, before anybody tidies up, and cuts off what
/// it is being sent.
#[tokio::test]
async fn another_password_or_second_factor_ends_every_stick_at_once() {
    let setup = Setup::new("rescue-factor").await;
    let (own, other) = (setup.own.id, setup.other.id);
    let open = async |device: i64, image: i64, factor: Option<&str>| {
        let body = json!({ "password": PASSWORD, "code": factor });
        let made = setup.ask_code(device, body).await;
        let opened = setup.begin(made.body["code"].as_str().unwrap()).await;
        let token = opened.body["token"].as_str().unwrap().to_owned();
        assert_eq!(setup.blocks(&token, image, 0).await.status, 200);
        token
    };
    let ended = setup.server.app.rescue.ended.subscribe();
    let is_over = async |tokens: [String; 2], sessions: usize| {
        for token in tokens {
            assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));
        }
        assert_eq!(ended.borrow().len(), sessions);
        for restore in setup.get("/restores").await.as_array().unwrap() {
            assert_eq!(restore["state"], "cancelled");
        }
        assert_eq!(setup.count("rescue_sessions").await, 0);
        assert_eq!(setup.count("rescue_codes").await, 0);
    };

    let tokens = [
        open(own, setup.images[0], None).await,
        open(other, setup.foreign, None).await,
    ];
    let (_, codes) = setup.server.turn_on(&setup.cookie, PASSWORD).await;
    is_over(tokens, 2).await;

    let tokens = [
        open(own, setup.images[0], Some(&codes[0])).await,
        open(other, setup.foreign, Some(&codes[1])).await,
    ];
    let body = json!({ "password": PASSWORD, "code": codes[2] });
    let off = setup
        .server
        .post("/second-factor/disable", &setup.cookie, body);
    assert_eq!(off.await.status, 204);
    is_over(tokens, 4).await;

    let tokens = [
        open(own, setup.images[0], None).await,
        open(other, setup.foreign, None).await,
    ];
    let body = json!({ "old": PASSWORD, "new": "another good password" });
    let changed = setup.server.post("/password", &setup.cookie, body);
    assert_eq!(changed.await.status, 204);
    is_over(tokens, 6).await;
}

/// `reset-password` is a process of its own: the server that still runs sees it when it tidies up.
#[tokio::test]
async fn a_session_ended_from_outside_is_cut_off_with_the_next_round() {
    let setup = Setup::new("rescue-outside").await;
    let token = setup.open(setup.own.id).await;
    let others = setup.open(setup.other.id).await;
    for (token, image) in [(&token, setup.images[0]), (&others, setup.foreign)] {
        assert_eq!(setup.blocks(token, image, 0).await.status, 200);
    }
    let app = &setup.server.app;
    let ended = app.rescue.ended.subscribe();
    app.tidy(now_ms()).await;
    assert!(ended.borrow().is_empty(), "both go on");
    app.admin.forget_password().await.unwrap();
    assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));
    app.tidy(now_ms()).await;
    assert_eq!(ended.borrow().len(), 2);
}

#[tokio::test]
async fn a_code_that_is_used_is_told_and_noted_as_the_deed_of_the_stick() {
    let setup = Setup::new("rescue-used").await;
    let pool = setup.server.app.store.pool();
    let untold = async || -> (bool, bool) {
        sqlx::query_as("SELECT rescue_told = 0, stick_told = 0 FROM devices WHERE id = ?")
            .bind(setup.own.id)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let code = setup.make(setup.own.id).await;
    setup.begin("wrong").await;
    assert_eq!(untold().await, (true, false));
    let token = setup.begin(&code).await.body["token"].clone();
    let token = token.as_str().unwrap();
    assert_eq!(untold().await, (true, true));
    let image = setup.images[0];
    assert_eq!(setup.blocks(token, image, 0).await.status, 200);
    assert_eq!(setup.result(token, image, restored()).await.status, 204);

    let found = setup.get("/activity").await;
    let found = found.as_array().unwrap().iter();
    let of_stick: Vec<_> = found
        .filter(|entry| entry["deed"].as_str().unwrap().starts_with("rescue"))
        .map(|entry| {
            assert_eq!(
                (&entry["about"], &entry["member"]),
                (&json!("Own"), &Value::Null)
            );
            (
                entry["deed"].as_str().unwrap(),
                entry["role"].as_str().unwrap(),
                entry["address"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        of_stick,
        [
            ("rescue_restored", "stick", None),
            ("rescue_read", "stick", None),
            ("rescue_session", "stick", Some("127.0.0.1")),
            ("rescue_code", "admin", None),
        ]
    );
}

#[tokio::test]
async fn a_stick_reads_the_images_of_its_computer_and_nothing_else() {
    let setup = Setup::new("rescue-read").await;
    let token = setup.open(setup.own.id).await;
    let [old, new] = setup.images;

    let listed = setup.read("/images", &token).await;
    let listed = listed.body["images"].as_array().unwrap().clone();
    let ids: Vec<_> = listed.iter().map(|image| &image["snapshot_id"]).collect();
    assert_eq!(ids, [&json!(new), &json!(old)]);
    assert_eq!(listed[0]["job_name"], "Whole disk");
    assert_eq!(listed[0]["disk"]["serial"], "Own");

    // The whole image, page by page.
    let page = setup.blocks(&token, new, 0).await;
    assert_eq!(page.status, 200, "{}", page.text);
    let page: ImagePage = serde_json::from_slice(&page.bytes).unwrap();
    assert_eq!(page.blocks, [Block::Chunk(ChunkId::of(b"first"))]);
    assert_eq!(setup.chunk(&token, new, 0, b"first").await.bytes, b"first");
    assert_eq!(setup.chunk(&token, new, 1, b"third").await.bytes, b"third");
    assert_eq!(setup.blocks(&token, new, 1).await.status, 200);
    assert_eq!(says(&setup.blocks(&token, new, 2).await).0, 404);

    // Only what the named page of the named image has.
    for (page, content) in [
        (0, &b"third"[..]),
        (1, b"second"),
        (0, b"secret"),
        (0, b"file"),
        (9, b"first"),
    ] {
        let refused = setup.chunk(&token, new, page, content).await;
        assert_eq!(says(&refused), (403, "not_included"), "{page}");
    }
    // Not begun, so nothing keeps it from being deleted.
    assert_eq!(
        says(&setup.chunk(&token, old, 0, b"first").await),
        (409, "over")
    );
    for snapshot in [setup.foreign, setup.files, 9999] {
        let refused = setup.blocks(&token, snapshot, 0).await;
        assert_eq!(says(&refused), (404, "not_found"), "{snapshot}");
        let refused = setup.chunk(&token, snapshot, 0, b"secret").await;
        assert_eq!(says(&refused), (409, "over"), "{snapshot}");
        let refused = setup.result(&token, snapshot, restored()).await;
        assert_eq!(says(&refused), (409, "over"), "{snapshot}");
    }

    // No other credential opens these routes, and this one opens no other.
    let device = &setup.own.token;
    for other in ["", "x", device, &setup.other.token] {
        assert_eq!(says(&setup.read("/images", other).await), (401, "token"));
        assert_eq!(setup.blocks(other, new, 0).await.status, 401);
        assert_eq!(setup.chunk(other, new, 0, b"first").await.status, 401);
        assert_eq!(setup.result(other, new, restored()).await.status, 401);
    }
    let admin = setup.server.get("/rescue/images", &setup.cookie).await;
    assert_eq!(admin.status, 401);
    let poll = setup.server.agent(
        "GET",
        "/poll?revision=0&agent_version=1",
        &token,
        Value::Null,
    );
    assert_eq!(poll.await.status, 401);
    let headers = format!("x-hangar-backup: 1\r\nAuthorization: Bearer {token}\r\n");
    let web = setup.server.raw("GET", "/api/v1/devices", &headers, "");
    assert_eq!(web.await.status, 401);
}

#[tokio::test]
async fn what_a_stick_reads_is_not_deleted_and_is_in_the_history() {
    let setup = Setup::new("rescue-history").await;
    let token = setup.open(setup.own.id).await;
    let [old, new] = setup.images;
    assert_eq!(setup.blocks(&token, old, 0).await.status, 200);

    // Neither by hand nor by the rule of the job.
    let refused = setup.delete(old).await;
    assert_eq!(refused.status, 409, "{}", refused.text);
    let app = &setup.server.app;
    common::backups::keep_last(app, setup.own.disk.job, 1).await;
    age(app, setup.own.disk.job, 30).await;
    app.clean().await;
    assert!(common::backups::left(app).await.contains(&old));
    assert_eq!(
        setup.chunk(&token, old, 1, b"second").await.bytes,
        b"second"
    );

    // It runs in the history, is no order of the device and holds nothing up there.
    let history = setup.get("/restores").await;
    assert_eq!(history.as_array().unwrap().len(), 1);
    assert_eq!(
        (&history[0]["state"], &history[0]["rescue"]),
        (&json!("running"), &json!(true))
    );
    assert_eq!(history[0]["snapshot_id"], old);
    assert!(history[0]["rescue_disk"].is_null());
    let id = history[0]["id"].clone();
    let path = format!("/poll?revision=99&agent_version=1&features={FEATURES}");
    let device = &setup.own.token;
    let poll = setup.server.agent("GET", &path, device, Value::Null).await;
    assert_eq!(poll.body["commands"], json!([]));
    let path = format!("/commands/{id}/result");
    let done = json!({
        "result": "restored", "files": 1, "bytes": 6, "kept": 0, "failed": 0, "warnings": []
    });
    let taken = setup.server.agent("POST", &path, device, done).await;
    assert_eq!(taken.status, 404, "{}", taken.text);
    let path = format!("/commands/{id}/image?page=0");
    let taken = setup.server.agent("GET", &path, device, Value::Null).await;
    assert_eq!(says(&taken), (409, "over"));

    // A result needs a disk that can be told, and the first word counts.
    let mut wrong = restored();
    wrong["disk"]["serial"] = json!(" ");
    assert_eq!(
        says(&setup.result(&token, old, wrong).await),
        (422, "target")
    );
    assert_eq!(setup.result(&token, old, restored()).await.status, 204);
    let failed = json!({
        "disk": { "serial": "New", "bytes": 1 << 30 },
        "outcome": { "result": "failed", "message": "the disk is gone" }
    });
    assert_eq!(setup.result(&token, old, failed.clone()).await.status, 204);
    let one = setup.get(&format!("/restores/{id}")).await;
    assert_eq!(one["state"], "succeeded");
    assert_eq!(
        one["rescue_disk"],
        json!({ "serial": "New", "bytes": 1 << 30 })
    );
    assert_eq!(
        says(&setup.chunk(&token, old, 0, b"first").await),
        (409, "over")
    );
    assert_eq!(setup.delete(old).await.status, 204);

    // The same session goes on with another image.
    assert_eq!(setup.blocks(&token, new, 0).await.status, 200);
    assert_eq!(setup.result(&token, new, failed).await.status, 204);
    let history = setup.get("/restores").await;
    assert_eq!(history[0]["state"], "failed");
    assert_eq!(history[0]["rescue_disk"]["serial"], "New");
    assert_eq!(
        setup.deeds().await,
        [
            "rescue_code",
            "rescue_session",
            "rescue_read",
            "rescue_restored",
            "rescue_read",
            "rescue_failed"
        ]
    );
}

#[tokio::test]
async fn a_stick_goes_on_after_a_restart_and_reads_an_image_as_one_entry() {
    let root = root("rescue-resume");
    let hold = Duration::from_millis(50);
    let mut setup = Setup::with(Server::start_in(&root, true, hold).await).await;
    let token = setup.open(setup.own.id).await;
    let image = setup.images[1];
    assert_eq!(setup.blocks(&token, image, 0).await.status, 200);

    setup.server.stop().await;
    setup.server = Server::start_in(&root, true, hold).await;
    assert_eq!(
        setup.chunk(&token, image, 1, b"third").await.bytes,
        b"third"
    );
    assert_eq!(setup.blocks(&token, image, 1).await.status, 200);
    assert_eq!(setup.result(&token, image, restored()).await.status, 204);
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM commands")
        .fetch_one(&setup.server.app.store.pool())
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

/// Every way an access ends: the stick is out at once, the image is free, the history says so.
#[tokio::test]
async fn every_end_of_the_access_locks_the_stick_out_at_once() {
    let setup = Setup::new("rescue-ends").await;
    let own = setup.own.id;
    let image = setup.images[0];
    let begun = async || {
        let token = setup.open(own).await;
        assert_eq!(setup.blocks(&token, image, 0).await.status, 200);
        token
    };
    let is_out = async |token: &str, state: &str| {
        assert_eq!(says(&setup.read("/images", token).await), (401, "token"));
        let chunk = setup.chunk(token, image, 0, b"first").await;
        assert_eq!(says(&chunk), (401, "token"));
        assert_eq!(setup.get("/restores").await[0]["state"], state);
    };

    let token = begun().await;
    setup.make(own).await;
    is_out(&token, "cancelled").await;

    let token = begun().await;
    assert_eq!(setup.end(own).await.status, 204);
    is_out(&token, "cancelled").await;
    assert_eq!(setup.end(own).await.status, 204, "nothing to end is fine");
    assert_eq!(says(&setup.end(99).await), (404, "not_found"));
    // The code as well, also before it was used.
    let code = setup.make(own).await;
    assert_eq!(setup.end(own).await.status, 204);
    assert_eq!(says(&setup.begin(&code).await), (403, "rescue_code"));

    // The admin withdraws the entry in the history.
    let token = begun().await;
    let id = setup.get("/restores").await[0]["id"].clone();
    let path = format!("/commands/{id}/cancel");
    let cancelled = setup.server.post(&path, &setup.cookie, Value::Null).await;
    assert_eq!(cancelled.status, 204, "{}", cancelled.text);
    is_out(&token, "cancelled").await;

    // Its day is over.
    let token = begun().await;
    setup.sql("UPDATE rescue_sessions SET expires_ms = 1").await;
    assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));
    setup.server.app.tidy(now_ms()).await;
    is_out(&token, "failed").await;
    let deleted = setup.server.app.store.delete_snapshot(setup.images[1]);
    assert!(!matches!(deleted.await, Err(StoreError::Locked { .. })));

    // Another password: whoever had the old one could have made the code.
    let token = begun().await;
    let body = json!({ "old": PASSWORD, "new": "another good password" });
    let changed = setup.server.post("/password", &setup.cookie, body).await;
    assert_eq!(changed.status, 204, "{}", changed.text);
    assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM rescue_codes) + (SELECT COUNT(*) FROM rescue_sessions)",
    )
    .fetch_one(&setup.server.app.store.pool())
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn taking_the_access_of_a_computer_or_deleting_it_ends_its_stick_alone() {
    let setup = Setup::new("rescue-device").await;
    let own = setup.own.id;
    let others = setup.open(setup.other.id).await;
    let token = setup.open(own).await;
    assert_eq!(setup.blocks(&token, setup.images[0], 0).await.status, 200);
    let web = async |method: &str, path: String| {
        let answer = setup.server.web(method, &path, &setup.cookie, Value::Null);
        let answer = answer.await;
        assert_eq!(answer.status, 204, "{}", answer.text);
    };
    web("DELETE", format!("/devices/{own}/access")).await;
    assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));

    // Its backups are still there, and this is the case a stick is made for.
    let token = setup.open(own).await;
    assert_eq!(setup.blocks(&token, setup.images[0], 0).await.status, 200);
    web(
        "POST",
        format!("/commands/{}/cancel", setup.get("/restores").await[0]["id"]),
    )
    .await;
    let token = setup.open(own).await;
    web("DELETE", format!("/devices/{own}")).await;
    assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));
    assert_eq!(setup.read("/images", &others).await.status, 200);
}

#[tokio::test]
async fn a_computer_without_an_image_gets_no_code() {
    let setup = Setup::new("rescue-none").await;
    setup.sql("DELETE FROM runs WHERE job_id IN (SELECT id FROM jobs WHERE json_type(settings, '$.image') IS NOT NULL)").await;
    let refused = setup.ask_code(setup.own.id, json!({ "password": PASSWORD }));
    assert_eq!(says(&refused.await), (409, "no_backup"));
}

#[tokio::test]
async fn one_session_reads_a_limited_number_of_images() {
    let setup = Setup::new("rescue-most").await;
    let token = setup.open(setup.own.id).await;
    let image = setup.images[0];
    for _ in 0..100 {
        assert_eq!(setup.blocks(&token, image, 0).await.status, 200);
        assert_eq!(setup.result(&token, image, restored()).await.status, 204);
    }
    let refused = setup.blocks(&token, image, 0).await;
    assert_eq!(says(&refused), (409, "too_many_restores"));
}

#[tokio::test]
async fn a_member_makes_no_code_and_a_member_is_no_stick() {
    let setup = Setup::new("rescue-member").await;
    let own = setup.own.id;
    let (_, anna) = setup.server.member(&setup.cookie, "Anna", &[own]).await;
    let password = json!({ "password": common::people::MEMBER_PASSWORD });
    let path = format!("/devices/{own}/rescue");
    let refused = setup.server.post(&path, &anna, password).await;
    assert_eq!(says(&refused), (403, "admin_only"));
    let image = setup.images[0];
    for (method, path) in [
        ("GET", "/rescue/images".to_owned()),
        ("GET", format!("/rescue/images/{image}/blocks?page=0")),
        (
            "GET",
            format!(
                "/rescue/images/{image}/chunks/{}?page=0",
                ChunkId::of(b"first")
            ),
        ),
        ("POST", format!("/rescue/images/{image}/result")),
    ] {
        let answer = setup.server.web(method, &path, &anna, restored()).await;
        assert_eq!(says(&answer), (401, "token"), "{path}");
    }
    // What the admin's stick reads is not in the history of a member.
    let token = setup.open(own).await;
    assert_eq!(setup.blocks(&token, image, 0).await.status, 200);
    let history = setup.server.get("/restores", &anna).await.body;
    assert_eq!(history, json!([]));
}

/// A large disk takes more than a day to write.
#[tokio::test]
async fn a_session_goes_on_while_the_image_is_read_but_not_for_ever() {
    let setup = Setup::new("rescue-long").await;
    let token = setup.open(setup.own.id).await;
    let image = setup.images[0];
    assert_eq!(setup.blocks(&token, image, 0).await.status, 200);
    let left = async || -> i64 {
        let expires: i64 = sqlx::query_scalar("SELECT expires_ms FROM rescue_sessions")
            .fetch_one(&setup.server.app.store.pool())
            .await
            .unwrap();
        expires - now_ms()
    };
    // As if a day had nearly passed, and the last sign of the reading long ago.
    let nearly_over = "UPDATE rescue_sessions SET expires_ms = expires_ms - 86395000";
    let unsigned = "UPDATE commands SET sign_ms = 0";

    setup.sql(nearly_over).await;
    setup.sql(unsigned).await;
    // Looking at the list is no reading.
    assert_eq!(setup.read("/images", &token).await.status, 200);
    assert!(left().await <= 10_000);
    assert_eq!(setup.chunk(&token, image, 0, b"first").await.status, 200);
    assert!(left().await > RESCUE_SESSION_MS - 60_000);

    // Seven days after the code at the latest.
    let an_hour = 3_600_000;
    setup
        .sql("UPDATE rescue_sessions SET ends_ms = ends_ms - 601200000")
        .await;
    setup.sql(nearly_over).await;
    setup.sql(unsigned).await;
    assert_eq!(setup.chunk(&token, image, 0, b"first").await.status, 200);
    let now = left().await;
    assert!(now <= an_hour && now > an_hour - 60_000, "{now}");
}

#[tokio::test]
async fn a_stick_that_is_through_gives_its_session_up() {
    let setup = Setup::new("rescue-leave").await;
    let token = setup.open(setup.own.id).await;
    let image = setup.images[0];
    assert_eq!(setup.blocks(&token, image, 0).await.status, 200);
    let left = setup.stick("DELETE", "/session", &token, Value::Null).await;
    assert_eq!(left.status, 204, "{}", left.text);
    assert_eq!(says(&setup.read("/images", &token).await), (401, "token"));
    assert_eq!(setup.count("rescue_sessions").await, 0);
    assert_eq!(setup.get("/restores").await[0]["state"], "cancelled");
    assert_eq!(setup.deeds().await.last().unwrap(), "rescue_ended");
    let nobody = setup.stick("DELETE", "/session", "", Value::Null).await;
    assert_eq!(nobody.status, 401);
}

#[tokio::test]
async fn the_list_names_the_sector_size_a_disk_needs() {
    let setup = Setup::new("rescue-sector").await;
    let token = setup.open(setup.own.id).await;
    let listed = setup.read("/images", &token).await;
    assert!(listed.body["images"][0]["sector"].is_null());

    let store = &setup.server.app.store;
    let run = start(store, setup.own.disk).await;
    let content = vec![7_u8; 4096];
    put(store, run, &content).await.unwrap();
    let page = ImagePage {
        page: 0,
        parts: vec![ImagePart {
            sector: Some(4096),
            len: 4096,
        }],
        first: 0,
        blocks: vec![Block::Chunk(ChunkId::of(&content))],
    };
    store.put_image_page(run, page).await.unwrap();
    let ended = end(RunState::Succeeded, 1);
    store.finish_run(run, ended).await.unwrap();
    let listed = setup.read("/images", &token).await;
    assert_eq!(listed.body["images"][0]["snapshot_id"], run.run);
    assert_eq!(listed.body["images"][0]["sector"], 4096);
}
