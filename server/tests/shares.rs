//! Links to a file or folder of a backup for somebody without an account: what they open, for how long and how
//! often, what ends them, and that nothing but its name comes out.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::{Entry, EntryKind, RunState};
use hangar_backup_server::store::NewRun;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::archives::*;
use common::backups::*;
use common::fakes::Web;
use common::people::{now_ms, MEMBER_PASSWORD};
use common::*;

const HOUR_MS: i64 = 60 * 60 * 1000;
const FILE: &str = "/home/me/Secret plan.txt";
const LARGE: &str = "/home/me/large.bin";
const LINK: &str = "/home/me/hidden link";
const CONTENT: &[u8] = b"what is planned";
/// Of the large file. Far more altogether than what a connection holds on the way.
const CHUNKS: u8 = 40;
const CHUNK: usize = 1024 * 1024;

fn chunk(index: u8) -> Vec<u8> {
    vec![index; CHUNK]
}

fn link(path: &str, target: &str) -> Entry {
    Entry {
        kind: EntryKind::Symlink {
            target: target.into(),
            folder: false,
        },
        ..file(path, &[])
    }
}

struct Setup {
    server: Server,
    admin: String,
    job: NewRun,
    snapshot: i64,
}

/// A backup with a small file, a large one and an empty one.
async fn back_up_files(server: &Server, job: NewRun) -> i64 {
    let store = &server.app.store;
    let run = start(store, job).await;
    put(store, run, CONTENT).await.unwrap();
    let mut large = Vec::new();
    for index in 0..CHUNKS {
        large.push(chunk(index));
        put(store, run, large.last().unwrap()).await.unwrap();
    }
    let large: Vec<&[u8]> = large.iter().map(Vec::as_slice).collect();
    let mut entries = home();
    entries.push(file(FILE, &[CONTENT]));
    entries.push(file("/home/me/empty", &[]));
    entries.push(link(LINK, "/etc/passwd"));
    entries.push(file(LARGE, &large));
    store.put_page(run, 0, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    run.run
}

impl Setup {
    async fn new(test: &str) -> Self {
        let server = Server::start_in(&root(test), false, Duration::from_millis(50)).await;
        let admin = server.set_up().await;
        let job = add_job(&server.app.store, 1).await;
        let statement = "UPDATE devices SET name = 'Office PC'";
        sqlx::query(statement)
            .execute(&server.app.store.pool())
            .await
            .unwrap();
        let snapshot = back_up_files(&server, job).await;
        Self {
            server,
            admin,
            job,
            snapshot,
        }
    }

    async fn make(&self, path: &str, hours: Value, downloads: Value) -> Answer {
        let body = json!({ "path": path, "valid_hours": hours, "max_downloads": downloads });
        let to = format!("/snapshots/{}/shares", self.snapshot);
        self.server.post(&to, &self.admin, body).await
    }

    /// The id and the token.
    async fn share(&self, path: &str, downloads: Value) -> (i64, String) {
        let made = self.make(path, json!(24), downloads).await;
        assert_eq!(made.status, 200, "{}", made.text);
        let token = made.body["token"].as_str().unwrap().to_owned();
        (made.body["id"].as_i64().unwrap(), token)
    }

    /// With a password.
    async fn protect(&self, path: &str, password: &str, downloads: Value) -> Answer {
        let body = json!({ "path": path, "valid_hours": 24, "max_downloads": downloads,
                           "password": password });
        let to = format!("/snapshots/{}/shares", self.snapshot);
        self.server.post(&to, &self.admin, body).await
    }

    async fn list(&self) -> Vec<Value> {
        let answer = self.server.get("/shares", &self.admin).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body.as_array().unwrap().clone()
    }

    async fn stop_share(&self, id: i64) -> u16 {
        let path = format!("/shares/{id}");
        let ended = self.server.web("DELETE", &path, &self.admin, Value::Null);
        ended.await.status
    }

    async fn sql(&self, statement: &'static str) {
        let pool = self.server.app.store.pool();
        sqlx::query(statement).execute(&pool).await.unwrap();
    }

    /// Of the entries, newest first.
    async fn deeds(&self) -> Vec<(String, String, Value)> {
        let found = self.server.get("/activity", &self.admin).await;
        let text = |entry: &Value, key: &str| entry[key].as_str().unwrap().to_owned();
        let entries = found.body.as_array().expect(&found.text).clone();
        let deeds = entries.iter().map(|entry| {
            let deed = text(entry, "deed");
            (text(entry, "role"), deed, entry["about"].clone())
        });
        deeds
            .filter(|(_, deed, _)| deed.starts_with("share_"))
            .collect()
    }
}

/// From an address of the documentation, as behind a proxy.
fn of(address: u8, kind: &str) -> String {
    format!("Content-Type: {kind}\r\nX-Forwarded-For: 203.0.113.{address}\r\n")
}

async fn look_from(server: &Server, address: u8, token: &str) -> Answer {
    let headers = of(address, "application/json");
    let body = json!({ "token": token }).to_string();
    server.raw("POST", "/api/v1/share", &headers, &body).await
}

async fn load_from(server: &Server, address: u8, token: &str) -> Answer {
    let headers = of(address, "application/x-www-form-urlencoded");
    let body = format!("token={token}");
    server
        .raw("POST", "/api/v1/share/download", &headers, &body)
        .await
}

/// What both routes say to this password.
async fn look_with(server: &Server, token: &str, password: Value) -> Answer {
    let body = json!({ "token": token, "password": password }).to_string();
    let headers = of(1, "application/json");
    server.raw("POST", "/api/v1/share", &headers, &body).await
}

/// `password`: of letters and digits.
async fn load_with(server: &Server, token: &str, password: &str) -> Answer {
    let headers = of(1, "application/x-www-form-urlencoded");
    let body = format!("token={token}&password={password}");
    server
        .raw("POST", "/api/v1/share/download", &headers, &body)
        .await
}

async fn look(server: &Server, token: &str) -> Answer {
    look_from(server, 1, token).await
}

async fn load(server: &Server, token: &str) -> Answer {
    load_from(server, 1, token).await
}

/// The same words for every reason, in both places.
async fn assert_gone(server: &Server, address: u8, token: &str) {
    for answer in [
        look_from(server, address, token).await,
        load_from(server, address, token).await,
    ] {
        assert_eq!((answer.status, answer.code()), (404, "share_gone"));
        let message = "this link opens nothing (any more)";
        assert_eq!(
            answer.body,
            json!({ "code": "share_gone", "message": message })
        );
        assert_eq!(answer.header("content-disposition"), None);
    }
}

/// Asks for a download and reads only its beginning.
async fn begin(server: &Server, token: &str) -> (TcpStream, Vec<u8>) {
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    let body = format!("token={token}");
    let request = format!(
        "POST /api/v1/share/download HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        server.address,
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = vec![0; 100_000];
    stream.read_exact(&mut answer).await.unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 200"));
    (stream, answer)
}

/// How many bytes of the file came altogether.
async fn rest((mut stream, mut answer): (TcpStream, Vec<u8>)) -> usize {
    let _ = stream.read_to_end(&mut answer).await;
    let head = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    answer.len() - head - 4
}

const ALL: usize = CHUNKS as usize * CHUNK;

#[tokio::test]
async fn a_link_gives_its_one_file_and_nothing_else() {
    let setup = Setup::new("share-file").await;
    let server = &setup.server;
    let before = now_ms();
    let made = setup.make(FILE, json!(1), json!(3)).await;
    assert_eq!(made.status, 200, "{}", made.text);
    assert_eq!(made.header("cache-control"), Some("no-store"));
    let expires = made.body["expires_ms"].as_i64().unwrap();
    assert!((before + HOUR_MS..=now_ms() + HOUR_MS).contains(&expires));
    let token = made.body["token"].as_str().unwrap();
    // 32 bytes in base64url.
    assert_eq!(token.len(), 43);
    let is_url = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    assert!(token.chars().all(is_url));

    let found = look(server, token).await;
    assert_eq!(found.status, 200, "{}", found.text);
    assert_eq!(
        found.body,
        json!({ "name": "Secret plan.txt", "size": 15, "folder": false, "expires_ms": expires,
                "downloads_left": 3 })
    );
    assert_eq!(found.header("cache-control"), Some("no-store"));

    let loaded = load(server, token).await;
    assert_eq!((loaded.status, &loaded.bytes[..]), (200, CONTENT));
    for (name, value) in [
        (
            "content-disposition",
            "attachment; filename*=UTF-8''Secret%20plan.txt",
        ),
        ("content-type", "application/octet-stream"),
        ("content-length", "15"),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("content-security-policy", "default-src 'none'; sandbox"),
    ] {
        assert_eq!(loaded.header(name), Some(value), "{name}");
    }
    assert_eq!(loaded.header("set-cookie"), None);
    // Neither where the file was nor whose it is.
    for answer in [&found, &loaded] {
        let all = format!("{}{}", answer.head, answer.text);
        for secret in ["/home", "Office", "\"j\"", token] {
            assert!(!all.contains(secret), "{secret} in {all}");
        }
    }

    // Looking uses nothing up.
    let left = look(server, token).await.body["downloads_left"].clone();
    assert_eq!(left, 2);
    let listed = setup.list().await;
    assert_eq!(
        listed,
        [json!({
            "id": made.body["id"], "snapshot_id": setup.snapshot, "device_name": "Office PC",
            "job_name": "j", "path": FILE, "size": 15, "folder": false,
            "has_password": false, "created_ms": expires - HOUR_MS,
            "expires_ms": expires, "downloads": 1, "max_downloads": 3
        })]
    );

    // An empty file, as often as somebody likes.
    let (_, empty) = setup.share("/home/me/empty", Value::Null).await;
    assert_eq!(
        look(server, &empty).await.body["downloads_left"],
        Value::Null
    );
    for _ in 0..3 {
        let loaded = load(server, &empty).await;
        assert_eq!((loaded.status, loaded.bytes.len()), (200, 0));
    }
    let listed = setup.list().await;
    assert_eq!(
        (&listed[0]["path"], &listed[0]["downloads"]),
        (&json!("/home/me/empty"), &json!(3))
    );
    setup.server.stop().await;
}

#[tokio::test]
async fn only_what_is_there_and_only_within_the_limits() {
    let setup = Setup::new("share-limits").await;
    let day = || json!(24);
    for (path, hours, downloads, status, code) in [
        (FILE, json!(0), json!(1), 400, "bad_request"),
        (FILE, json!(721), json!(1), 400, "bad_request"),
        (FILE, day(), json!(0), 400, "bad_request"),
        (FILE, day(), json!(101), 400, "bad_request"),
        (LINK, day(), json!(1), 400, "bad_request"),
        ("/home/me/none", day(), json!(1), 404, "not_found"),
    ] {
        let refused = setup.make(path, hours, downloads).await;
        let answer = (refused.status, refused.code());
        assert_eq!(answer, (status, code), "{path}: {}", refused.text);
        assert!(!refused.text.contains("/home"), "{}", refused.text);
    }
    for odd in [json!(-1), json!("1"), json!(1.5)] {
        let refused = setup.make(FILE, odd, json!(1)).await;
        assert!((400..500).contains(&refused.status), "{}", refused.text);
    }
    let body = json!({ "path": FILE, "valid_hours": 1, "max_downloads": 1 });
    let none = setup
        .server
        .post("/snapshots/999/shares", &setup.admin, body);
    assert_eq!(none.await.status, 404);
    for (hours, downloads) in [(1, 1), (720, 100)] {
        let made = setup.make(FILE, json!(hours), json!(downloads)).await;
        assert_eq!(made.status, 200, "{}", made.text);
    }
    assert_eq!(setup.list().await.len(), 2);
    assert_eq!(setup.stop_share(999).await, 404);
    setup.server.stop().await;
}

#[tokio::test]
async fn whatever_ends_a_link_sounds_the_same() {
    let setup = Setup::new("share-gone").await;
    let server = &setup.server;
    // Never one, and in every shape. Each from its own address, for the brake.
    let wrong = "A".repeat(43);
    for (address, token) in ["", "x", &wrong, "%00", &"A".repeat(5000)]
        .into_iter()
        .enumerate()
    {
        assert_gone(server, 10 + u8::try_from(address).unwrap(), token).await;
    }

    let (_, used) = setup.share(FILE, json!(1)).await;
    assert_eq!(load(server, &used).await.status, 200);
    assert_gone(server, 20, &used).await;
    assert_eq!(setup.list().await.len(), 0);

    let (id, ended) = setup.share(FILE, Value::Null).await;
    assert_eq!(setup.stop_share(id).await, 204);
    assert_gone(server, 21, &ended).await;
    assert_eq!(setup.stop_share(id).await, 404);

    let (_, old) = setup.share(FILE, Value::Null).await;
    setup.sql("UPDATE shares SET expires_ms = 1").await;
    assert_gone(server, 22, &old).await;
    assert_eq!(setup.list().await.len(), 0);
    server.app.tidy(now_ms()).await;
    let pool = server.app.store.pool();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM shares")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // The link does not keep the backup.
    let (_, orphan) = setup.share(FILE, Value::Null).await;
    let path = format!("/snapshots/{}", setup.snapshot);
    let deleted = server.web("DELETE", &path, &setup.admin, Value::Null).await;
    assert_eq!(deleted.status, 204, "{}", deleted.text);
    assert_gone(server, 23, &orphan).await;
    assert_eq!(setup.list().await.len(), 0);
    setup.server.stop().await;
}

/// The list says a file is there, the store does not have it any more.
#[tokio::test]
async fn a_file_that_cannot_be_read_uses_nothing_up() {
    let setup = Setup::new("share-damaged").await;
    let server = &setup.server;
    let (_, token) = setup.share(FILE, json!(1)).await;
    let chunks = folder_of("share-damaged").join("data/chunks");
    let away = folder_of("share-damaged").join("away");
    std::fs::rename(&chunks, &away).unwrap();
    std::fs::create_dir(&chunks).unwrap();
    let refused = load(server, &token).await;
    assert_ne!(refused.status, 200);
    std::fs::remove_dir_all(&chunks).unwrap();
    std::fs::rename(&away, &chunks).unwrap();
    // The smallest one is the little file.
    let size = |path: &String| std::fs::metadata(chunks.join(path)).unwrap().len();
    let small = tree(&chunks)
        .into_keys()
        .filter(|p| chunks.join(p).is_file());
    let small = chunks.join(small.min_by_key(size).unwrap());
    let whole = std::fs::read(&small).unwrap();
    std::fs::write(&small, vec![0x5a; whole.len()]).unwrap();
    let refused = load(server, &token).await;
    assert_eq!((refused.status, refused.code()), (404, "share_gone"));
    std::fs::write(&small, whole).unwrap();
    assert_eq!(load(server, &token).await.bytes, CONTENT);
    assert_eq!(load(server, &token).await.status, 404);
    setup.server.stop().await;
}

#[tokio::test]
async fn many_at_the_same_moment_get_no_more_than_are_left() {
    let setup = Setup::new("share-race").await;
    let server = Arc::new(setup.server);
    let body = json!({ "path": FILE, "valid_hours": 1, "max_downloads": 5 });
    let to = format!("/snapshots/{}/shares", setup.snapshot);
    let made = server.post(&to, &setup.admin, body).await;
    let token = made.body["token"].as_str().unwrap().to_owned();
    let asked: Vec<_> = (0..40)
        .map(|index| {
            let (server, token) = (server.clone(), token.clone());
            tokio::spawn(async move { load_from(&server, index, &token).await })
        })
        .collect();
    let mut whole = 0;
    for answer in asked {
        let answer = answer.await.unwrap();
        match answer.status {
            200 => {
                assert_eq!(answer.bytes, CONTENT);
                whole += 1;
            }
            404 => assert_eq!(answer.code(), "share_gone"),
            // All places taken for a moment, which uses nothing up.
            status => assert_eq!(status, 503, "{}", answer.text),
        }
    }
    // Some may have been told to come again.
    while load_from(&server, 50, &token).await.status == 200 {
        whole += 1;
    }
    assert_eq!(whole, 5);
    Arc::try_unwrap(server).ok().unwrap().stop().await;
}

#[tokio::test]
async fn what_ends_a_link_ends_its_downloads() {
    let setup = Setup::new("share-cut").await;
    let server = &setup.server;
    let whole = load(server, &setup.share(LARGE, json!(1)).await.1).await;
    assert_eq!((whole.status, whole.bytes.len()), (200, ALL));
    assert!((0..CHUNKS).all(|index| whole.bytes[usize::from(index) * CHUNK] == index));

    // Its last download goes on although nobody else gets one.
    let (_, token) = setup.share(LARGE, json!(1)).await;
    let running = begin(server, &token).await;
    assert_gone(server, 30, &token).await;
    server.app.tidy(now_ms()).await;
    assert_eq!(rest(running).await, ALL);

    let (id, token) = setup.share(LARGE, Value::Null).await;
    let running = begin(server, &token).await;
    assert_eq!(setup.stop_share(id).await, 204);
    let came = rest(running).await;
    assert!(came < ALL, "taken back: {came}");

    let (_, token) = setup.share(LARGE, Value::Null).await;
    let running = begin(server, &token).await;
    setup.sql("UPDATE shares SET expires_ms = 1").await;
    let came = rest(running).await;
    assert!(came < ALL, "expired: {came}");

    let (_, token) = setup.share(LARGE, Value::Null).await;
    let running = begin(server, &token).await;
    let path = format!("/snapshots/{}", setup.snapshot);
    let deleted = server.web("DELETE", &path, &setup.admin, Value::Null).await;
    assert_eq!(deleted.status, 204, "{}", deleted.text);
    let came = rest(running).await;
    assert!(came < ALL, "backup deleted: {came}");
    setup.server.stop().await;
}

/// Whoever stops reading keeps a place, and still nobody out who is signed in.
#[tokio::test]
async fn strangers_who_hold_every_place_do_not_keep_the_admin_out() {
    let setup = Setup::new("share-places").await;
    let server = &setup.server;
    let mut held = Vec::new();
    for _ in 0..2 {
        let (_, token) = setup.share(LARGE, Value::Null).await;
        for _ in 0..8 {
            held.push(begin(server, &token).await);
        }
        // One link has only its part.
        let refused = load(server, &token).await;
        assert_eq!(refused.status, 503, "{}", refused.text);
        assert!(refused.header("retry-after").is_some());
    }
    let (_, last) = setup.share(FILE, json!(1)).await;
    assert_eq!(load(server, &last).await.status, 503);
    let path = format!(
        "/snapshots/{}/file?path=/home/me/Secret%20plan.txt",
        setup.snapshot
    );
    for _ in 0..3 {
        let own = server.get(&path, &setup.admin).await;
        assert_eq!((own.status, &own.bytes[..]), (200, CONTENT));
    }
    drop(held);
    // Being refused used nothing up.
    let mut answer = load(server, &last).await;
    for _ in 0..20 {
        if answer.status == 200 {
            break;
        }
        answer = load(server, &last).await;
    }
    assert_eq!(answer.bytes, CONTENT);
    setup.server.stop().await;
}

#[tokio::test]
async fn whoever_guesses_is_told_to_wait_and_a_right_link_still_opens() {
    let setup = Setup::new("share-brake").await;
    let server = &setup.server;
    let (_, token) = setup.share(FILE, Value::Null).await;
    for _ in 0..5 {
        assert_gone(server, 1, "wrong").await;
    }
    for refused in [look(server, "wrong").await, load(server, "wrong").await] {
        let answer = (refused.status, refused.code());
        assert_eq!(answer, (429, "too_many_attempts"));
        assert!(refused.header("retry-after").is_some());
    }
    assert_eq!(look(server, &token).await.status, 200);
    assert_eq!(load(server, &token).await.bytes, CONTENT);
    // The next address has its own count, and nobody's sign-in is held up.
    assert_gone(server, 2, "wrong").await;
    assert_eq!(server.log_in(PASSWORD).await.status, 200);
    setup.server.stop().await;
}

#[tokio::test]
async fn at_most_a_hundred_are_open() {
    let setup = Setup::new("share-many").await;
    let mut first = None;
    for _ in 0..100 {
        first = first.or(Some(setup.share(FILE, json!(1)).await));
    }
    let refused = setup.make(FILE, json!(1), json!(1)).await;
    let answer = (refused.status, refused.code());
    assert_eq!(answer, (409, "too_many_shares"));
    // One that is used up makes room, and so does one that was ended.
    let (_, token) = first.unwrap();
    assert_eq!(load(&setup.server, &token).await.status, 200);
    let (id, _) = setup.share(FILE, json!(1)).await;
    assert_eq!(setup.make(FILE, json!(1), json!(1)).await.status, 409);
    assert_eq!(setup.stop_share(id).await, 204);
    setup.share(FILE, json!(1)).await;
    assert_eq!(setup.list().await.len(), 100);
    setup.server.stop().await;
}

/// Whoever took over the session of the admin could hand out files with it.
#[tokio::test]
async fn a_new_link_is_told_without_what_it_is_for() {
    let setup = Setup::new("share-told").await;
    let server = &setup.server;
    let web = Web::start().await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/a") }],
        "events": ["share_created"], "overdue_days": 5, "language": "en",
        "password": PASSWORD,
    });
    let saved = server.web("PUT", "/notices", &setup.admin, settings).await;
    assert_eq!(saved.status, 204, "{}", saved.text);
    server.app.notify(now_ms()).await;
    web.take();
    let (id, token) = setup.share(FILE, Value::Null).await;
    server.app.notify(now_ms()).await;
    let got = web.take();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body["event"], "share_created");
    assert_eq!(got[0].body["device_name"], "Office PC");
    let text = got[0].body.to_string();
    assert!(
        !text.contains(&token) && !text.contains("Secret plan"),
        "{text}"
    );
    assert_eq!(setup.stop_share(id).await, 204);
    server.app.notify(now_ms()).await;
    assert!(web.take().is_empty(), "the end of a link is no news");
    setup.server.stop().await;
}

/// The token and the names of files are in no table, no entry and no message.
#[tokio::test]
async fn nothing_that_is_kept_or_told_has_the_token_or_the_name() {
    let setup = Setup::new("share-kept").await;
    let server = &setup.server;
    let (id, token) = setup.share(FILE, Value::Null).await;
    for _ in 0..3 {
        assert_eq!(load(server, &token).await.status, 200);
    }
    // One an hour, or whoever has the link would fill the list.
    let guest = ("guest", "share_used", "Office PC");
    let made = ("admin", "share_created", "Office PC");
    let entry = |(actor, deed, about): (&str, &str, &str)| {
        (actor.to_owned(), deed.to_owned(), json!(about))
    };
    assert_eq!(setup.deeds().await, [guest, made].map(entry));
    assert_eq!(setup.stop_share(id).await, 204);
    let ended = ("admin", "share_ended", "Office PC");
    assert_eq!(setup.deeds().await, [ended, guest, made].map(entry));

    let activity = server.get("/activity", &setup.admin).await.text;
    let (_, token_kept) = setup.share(FILE, Value::Null).await;
    let listed = server.get("/shares", &setup.admin).await.text;
    for token in [&token, &token_kept] {
        assert!(!activity.contains(token.as_str()) && !listed.contains(token.as_str()));
    }
    assert!(!activity.contains("Secret plan"));
    setup.server.stop().await;
    let mut has_entries = false;
    for (name, bytes) in tree(&folder_of("share-kept").join("data")) {
        let has = |what: &str| {
            bytes
                .windows(what.len())
                .any(|part| part == what.as_bytes())
        };
        for secret in [&token, &token_kept, "Secret plan", "home/me"] {
            assert!(!has(secret), "{secret} in {name}");
        }
        has_entries |= has("share_created");
    }
    assert!(has_entries, "the database was among them");
}

const LOG_OF: &str = "HANGAR_BACKUP_TEST_SHARE_LOG";

/// This test runs itself once more and reads what the server in there writes.
#[tokio::test]
async fn the_log_has_neither_the_token_nor_the_name() {
    let tokens = folder_of("share-log-tokens");
    if let Some(tokens) = std::env::var_os(LOG_OF) {
        return write_a_log(Path::new(&tokens)).await;
    }
    std::fs::create_dir_all(tokens.parent().unwrap()).unwrap();
    let ran = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["the_log_has_neither_the_token_nor_the_name", "--exact"])
        .arg("--nocapture")
        .env(LOG_OF, &tokens)
        .output()
        .unwrap();
    let log = [ran.stdout, ran.stderr].map(|part| String::from_utf8_lossy(&part).into_owned());
    let log = log.concat();
    assert!(ran.status.success(), "{log}");
    assert!(log.contains("a shared file cannot be read"), "{log}");
    assert!(log.contains("a download breaks off"), "{log}");
    let tokens = std::fs::read_to_string(&tokens).unwrap();
    assert_eq!(tokens.lines().count(), 3);
    for secret in tokens.lines().chain(["Secret", "large.bin", "home/me"]) {
        assert!(!log.contains(secret), "{secret} in {log}");
    }
}

/// Everything that can go wrong with a link.
async fn write_a_log(tokens: &Path) {
    let setup = Setup::new("share-log").await;
    let server = &setup.server;
    let wrong = "W".repeat(43);
    assert_gone(server, 1, &wrong).await;
    let (id, large) = setup.share(LARGE, Value::Null).await;
    let running = begin(server, &large).await;
    assert_eq!(setup.stop_share(id).await, 204);
    assert!(rest(running).await < ALL);
    let (_, small) = setup.share(FILE, Value::Null).await;
    for stored in tree_of_files(&folder_of("share-log").join("data/chunks")) {
        let length = std::fs::metadata(&stored).unwrap().len();
        std::fs::write(&stored, vec![0x5a; usize::try_from(length).unwrap()]).unwrap();
    }
    assert_eq!(load(server, &small).await.code(), "share_gone");
    std::fs::write(tokens, [wrong, large, small].join("\n")).unwrap();
    setup.server.stop().await;
}

fn tree_of_files(root: &Path) -> Vec<PathBuf> {
    let found = tree(root).into_keys().map(|name| root.join(name));
    found.filter(|path| path.is_file()).collect()
}

/// It must be a form or JSON as said, never an address.
#[tokio::test]
async fn a_token_goes_in_a_body_only() {
    let setup = Setup::new("share-body").await;
    let server = &setup.server;
    let (_, token) = setup.share(FILE, json!(1)).await;
    let address = format!("/api/v1/share/download?token={token}");
    for method in ["GET", "HEAD", "POST"] {
        let headers = of(1, "application/x-www-form-urlencoded");
        let refused = server.raw(method, &address, &headers, "").await;
        assert!((400..500).contains(&refused.status), "{method}");
        assert!(!refused.text.contains(&token) && !refused.head.contains(&token));
    }
    let json = of(1, "application/json");
    let body = json!({ "token": token }).to_string();
    let path = "/api/v1/share/download";
    let refused = server.raw("POST", path, &json, &body).await;
    assert_eq!(refused.code(), "bad_request");
    let form = of(1, "application/x-www-form-urlencoded");
    let odd = format!("token={token}&more=1");
    let refused = server.raw("POST", path, &form, &odd).await;
    assert_eq!(refused.code(), "bad_request");
    assert!(!refused.text.contains(&token), "{}", refused.text);
    assert_eq!(look(server, &token).await.body["downloads_left"], 1);
    // The page itself, for whoever opens the link.
    let page = server.raw("GET", "/share", "", "").await;
    assert_eq!(page.status, 200);
    assert_eq!(page.header("referrer-policy"), Some("no-referrer"));
    setup.server.stop().await;
}

#[tokio::test]
async fn a_member_makes_sees_and_ends_none() {
    let setup = Setup::new("share-member").await;
    let server = &setup.server;
    let (id, token) = setup.share(FILE, Value::Null).await;
    let body = json!({ "name": "Anna", "devices": [setup.job.device], "password": PASSWORD });
    let added = server.post("/members", &setup.admin, body).await;
    assert_eq!(added.status, 200, "{}", added.text);
    let code = added.body["code"].as_str().unwrap();
    let anna = server.join(code, MEMBER_PASSWORD).await.cookie();
    // She may read the backup, and still not hand it out.
    let own = format!("/snapshots/{}/entries", setup.snapshot);
    assert_eq!(server.get(&own, &anna).await.status, 200);
    let body = json!({ "path": FILE, "valid_hours": 1, "max_downloads": 1 });
    let to = format!("/snapshots/{}/shares", setup.snapshot);
    let ended = format!("/shares/{id}");
    for refused in [
        server.post(&to, &anna, body).await,
        server.get("/shares", &anna).await,
        server.web("DELETE", &ended, &anna, Value::Null).await,
    ] {
        assert_eq!((refused.status, refused.code()), (403, "admin_only"));
    }
    assert_eq!(look(server, &token).await.status, 200);
    setup.server.stop().await;
}

/// Whoever knew the old password may have made one.
#[tokio::test]
async fn a_new_password_ends_all_links() {
    let setup = Setup::new("share-password").await;
    let server = &setup.server;
    let (_, token) = setup.share(FILE, Value::Null).await;
    let body = json!({ "old": PASSWORD, "new": "another good password" });
    let changed = server.post("/password", &setup.admin, body).await;
    assert!(changed.status < 300, "{}", changed.text);
    assert_gone(server, 1, &token).await;
    setup.server.stop().await;
}

/// A row somebody only copied within the database opens nothing.
#[tokio::test]
async fn what_a_link_is_for_cannot_be_swapped_in_the_database() {
    let setup = Setup::new("share-swapped").await;
    let server = &setup.server;
    let (_, token) = setup.share("/home/me/empty", Value::Null).await;
    setup.share(FILE, Value::Null).await;
    setup
        .sql("UPDATE shares SET file = (SELECT file FROM shares ORDER BY id DESC LIMIT 1)")
        .await;
    let refused = load(server, &token).await;
    assert_eq!((refused.status, refused.code()), (500, "internal"));
    assert!(!refused.text.contains("Secret"));
    // The one that is still right stays in the list.
    assert_eq!(setup.list().await.len(), 1);
    setup.server.stop().await;
}

#[tokio::test]
async fn an_image_of_a_disk_has_no_file_to_share() {
    let setup = Setup::new("share-image").await;
    setup
        .sql("UPDATE jobs SET settings = json_set(settings, '$.image', json('{}'))")
        .await;
    let refused = setup.make("/", json!(1), json!(1)).await;
    assert_eq!((refused.status, refused.code()), (400, "bad_request"));
    setup.server.stop().await;
}

#[tokio::test]
async fn the_entries_from_before_keep_their_numbers() {
    let folders = Folders::new("migration-shares");
    std::fs::create_dir_all(folders.data()).unwrap();
    let path = folders.data().join(DATABASE);
    std::fs::write(&path, b"").unwrap();
    let pool = connect(&path).await;
    let mut before = sqlx::migrate!("./migrations");
    let all = before.migrations.iter();
    before.migrations = all.filter(|one| one.version < 24).cloned().collect();
    before.run(&pool).await.unwrap();
    for statement in [
        "INSERT INTO activity (id, at_ms, role, member_id, member, deed, about, count, subject,
           address)
         VALUES (5, 1, 'member', 3, 'Anna', 'downloaded', 'PC', NULL, 4, NULL),
           (7, 2, 'stick', NULL, NULL, 'rescue_access_used', 'PC', 2, 8, '192.0.2.1'),
           (9, 3, 'admin', NULL, NULL, 'signed_in', NULL, NULL, NULL, NULL)",
        // The newest one went, and its number is not given again.
        "DELETE FROM activity WHERE id = 9",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let read = async || -> Vec<String> {
        sqlx::query_scalar(
            "SELECT concat_ws('|', id, at_ms, role, member_id, member, deed, about, count,
               subject, address) FROM activity ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let kept = read().await;
    assert_eq!(kept.len(), 2);
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    assert_eq!(read().await, kept);
    let next: i64 = sqlx::query_scalar(
        "INSERT INTO activity (at_ms, role, deed) VALUES (4, 'guest', 'share_used') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(next, 10);
    let indexes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'activity'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(indexes, 3);
    pool.close().await;
}

#[tokio::test]
async fn a_folder_comes_as_a_zip_and_does_not_say_where_it_was() {
    let setup = Setup::new("share-folder").await;
    let server = &setup.server;
    let (id, token) = setup.share("/home/me", json!(1)).await;
    let whole = u64::try_from(ALL + CONTENT.len()).unwrap();
    let found = look(server, &token).await;
    assert_eq!(found.status, 200, "{}", found.text);
    assert_eq!(
        (
            &found.body["name"],
            &found.body["size"],
            &found.body["folder"]
        ),
        (&json!("me"), &json!(whole), &json!(true))
    );
    let listed = setup.list().await;
    assert_eq!(listed[0]["id"], id);
    assert_eq!(
        (&listed[0]["path"], &listed[0]["size"], &listed[0]["folder"]),
        (&json!("/home/me"), &json!(whole), &json!(true))
    );

    // Without the end that only HTTP/1.1 tells, a broken download would look like a whole one.
    let body = format!("token={token}");
    let old = format!(
        "POST /api/v1/share/download HTTP/1.0\r\nHost: x\r\n{}Content-Length: {}\r\n\r\n{body}",
        of(1, "application/x-www-form-urlencoded"),
        body.len()
    );
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    stream.write_all(old.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.contains(" 505 "), "{answer}");

    let loaded = load(server, &token).await;
    assert_eq!(loaded.status, 200, "{}", loaded.text);
    assert_eq!(loaded.header("content-type"), Some("application/zip"));
    assert_eq!(loaded.header("x-content-type-options"), Some("nosniff"));
    let name = loaded.header("content-disposition").unwrap();
    assert_eq!(name, "attachment; filename*=UTF-8''me.zip");
    let (zip, is_whole) = joined(&loaded);
    assert!(is_whole);
    for secret in ["/home", "home/", "Office"] {
        let has = zip
            .windows(secret.len())
            .any(|part| part == secret.as_bytes());
        assert!(!has, "{secret}");
    }
    let path = folder_of("share-folder").join("got.zip");
    std::fs::write(&path, zip).unwrap();
    let told = read(&path, None);
    let names: Vec<_> = told
        .iter()
        .map(|one| one["name"].as_str().unwrap())
        .collect();
    for name in ["me/", "me/Secret plan.txt", "me/empty", "me/large.bin"] {
        assert!(names.contains(&name), "{names:?}");
    }
    assert!(!names.contains(&"me/hidden link"));
    assert_eq!(told.len(), 5, "and what is missing: {names:?}");

    // It was the only one.
    assert_gone(server, 40, &token).await;
    let used = (
        "guest".to_owned(),
        "share_used".to_owned(),
        json!("Office PC"),
    );
    assert_eq!(setup.deeds().await[0], used);

    // The whole backup, whose folder has no name.
    let (_, token) = setup.share("/", json!(1)).await;
    assert_eq!(look(server, &token).await.body["name"], "backup");
    assert_eq!(load(server, &token).await.status, 200);
    setup.server.stop().await;
}

#[tokio::test]
async fn what_ends_a_link_ends_the_download_of_its_folder() {
    let setup = Setup::new("share-folder-cut").await;
    let server = &setup.server;
    let (id, token) = setup.share("/home/me", Value::Null).await;
    let running = begin(server, &token).await;
    let second = begin(server, &token).await;
    // One link has only its part, and there is some for another.
    assert_eq!(load(server, &token).await.status, 503);
    let (_, other) = setup.share("/home/me", json!(1)).await;
    let (bytes, whole) = joined(&load(server, &other).await);
    assert!(whole && bytes.len() > ALL);
    assert_eq!(setup.stop_share(id).await, 204);
    for running in [running, second] {
        let came = rest(running).await;
        assert!(came < ALL, "taken back: {came}");
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn a_folder_that_is_too_large_gets_no_link() {
    let setup = Setup::new("share-folder-large").await;
    let store = &setup.server.app.store;
    let run = start(store, setup.job).await;
    put(store, run, CONTENT).await.unwrap();
    let mut first = home();
    first.push(folder("/home/me/less"));
    first.push(file("/home/me/less/a", &[CONTENT]));
    first.push(folder("/home/me/many"));
    // With the folder itself one too many.
    let many: Vec<_> = (0..100_000)
        .map(|index| file(&format!("/home/me/many/{index:06}"), &[]))
        .collect();
    let rest = many.chunks(1000).map(<[Entry]>::to_vec);
    let pages: Vec<_> = std::iter::once(first).chain(rest).collect();
    let count = u32::try_from(pages.len()).unwrap();
    for (number, page) in (0..).zip(pages) {
        store.put_page(run, number, page).await.unwrap();
    }
    let ended = store.finish_run(run, end(RunState::Succeeded, count)).await;
    ended.unwrap();
    let to = format!("/snapshots/{}/shares", run.run);
    for (path, status, code) in [
        ("/home/me/many", 422, "share_large"),
        ("/home/me", 422, "share_large"),
        ("/home/me/less", 200, ""),
        ("/home/me/many/000001", 200, ""),
    ] {
        let body = json!({ "path": path, "valid_hours": 1, "max_downloads": 1 });
        let made = setup.server.post(&to, &setup.admin, body).await;
        assert_eq!((made.status, made.code()), (status, code), "{path}");
        assert!(!made.text.contains("/home"));
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn a_link_with_a_password_says_nothing_without_it() {
    let setup = Setup::new("share-protected").await;
    let server = &setup.server;
    for password in ["", "short", &"x".repeat(201)] {
        let refused = setup.protect(FILE, password, json!(1)).await;
        assert_eq!((refused.status, refused.code()), (422, "password_length"));
    }
    let made = setup.protect(FILE, "sesame", json!(1)).await;
    assert_eq!(made.status, 200, "{}", made.text);
    let token = made.body["token"].as_str().unwrap();
    assert_eq!(setup.list().await[0]["has_password"], true);
    assert!(!server
        .get("/shares", &setup.admin)
        .await
        .text
        .contains("argon2"));

    let same = json!({ "code": "share_password", "message": "this link needs its password" });
    let long = "x".repeat(5000);
    for wrong in [
        Value::Null,
        json!(""),
        json!("Sesame"),
        json!("sesame "),
        json!(long),
    ] {
        let refused = look_with(server, token, wrong).await;
        assert_eq!((refused.status, &refused.body), (403, &same));
    }
    for refused in [
        load(server, token).await,
        load_with(server, token, "wrong1").await,
    ] {
        assert_eq!((refused.status, &refused.body), (403, &same));
        assert_eq!(refused.header("content-disposition"), None);
    }
    // Whether it has one is said only to whoever has the link.
    let wrong = look_with(server, &"A".repeat(43), json!("sesame")).await;
    assert_eq!(wrong.code(), "share_gone");

    let found = look_with(server, token, json!("sesame")).await;
    assert_eq!(
        (found.status, &found.body["downloads_left"]),
        (200, &json!(1))
    );
    assert_eq!(load_with(server, token, "sesame").await.bytes, CONTENT);
    let gone = look_with(server, token, json!("sesame")).await;
    assert_eq!(gone.code(), "share_gone");
    // A link without one does not mind.
    let (_, open) = setup.share(FILE, json!(1)).await;
    assert_eq!(load_with(server, &open, "whatever").await.bytes, CONTENT);
    setup.server.stop().await;
}

#[tokio::test]
async fn twenty_wrong_passwords_end_a_link() {
    let setup = Setup::new("share-guesses").await;
    let server = &setup.server;
    let made = setup.protect(FILE, "sesame", Value::Null).await;
    let token = made.body["token"].as_str().unwrap();
    for index in 0..19 {
        let refused = look_with(server, token, json!(format!("wrong {index}"))).await;
        assert_eq!(refused.code(), "share_password", "{index}");
        // A right one neither counts nor forgives, and one that is missing is no guess.
        assert_eq!(look_with(server, token, json!("sesame")).await.status, 200);
        assert_eq!(look(server, token).await.code(), "share_password");
    }
    let last = load_with(server, token, "wrong19").await;
    assert_eq!(last.code(), "share_password");
    let gone = look_with(server, token, json!("sesame")).await;
    assert_eq!((gone.status, gone.code()), (404, "share_gone"));
    assert_eq!(setup.list().await.len(), 0);
    setup.server.stop().await;
}

/// However many come at the same moment.
#[tokio::test]
async fn guesses_at_the_same_moment_are_no_more_than_twenty() {
    let setup = Setup::new("share-guess-race").await;
    let made = setup.protect(FILE, "sesame", Value::Null).await;
    let token = made.body["token"].as_str().unwrap().to_owned();
    let server = Arc::new(setup.server);
    let asked: Vec<_> = (0..60)
        .map(|index| {
            let (server, token) = (server.clone(), token.clone());
            let wrong = json!(format!("wrong {index}"));
            tokio::spawn(async move { look_with(&server, &token, wrong).await })
        })
        .collect();
    let mut checked = 0;
    for answer in asked {
        let answer = answer.await.unwrap();
        match answer.status {
            403 => checked += 1,
            // Ended, stopped by the brake for wrong links, or no place to check it.
            status => assert!([404, 429, 503].contains(&status), "{}", answer.text),
        }
    }
    assert!(checked <= 20, "{checked}");
    let pool = server.app.store.pool();
    let guesses: i64 = sqlx::query_scalar("SELECT guesses FROM shares")
        .fetch_one(&pool)
        .await
        .unwrap();
    // One more once the last of them was wrong.
    assert_eq!(guesses.min(20), checked);
    Arc::try_unwrap(server).ok().unwrap().stop().await;
}

/// As the version before wrote it: only path and size.
#[tokio::test]
async fn a_link_from_before_goes_on() {
    let setup = Setup::new("share-before").await;
    let server = &setup.server;
    let (id, token) = setup.share(FILE, Value::Null).await;
    let pool = server.app.store.pool();
    let hash: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM shares")
        .fetch_one(&pool)
        .await
        .unwrap();
    let context = [b"share".as_slice(), &hash].concat();
    let plain = json!({ "path": FILE, "size": 15 }).to_string();
    let seal = server.app.store.seal("share");
    let sealed = seal.seal(&context, plain.as_bytes()).unwrap();
    sqlx::query("UPDATE shares SET file = ? WHERE id = ?")
        .bind(sealed)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(look(server, &token).await.body["folder"], false);
    assert_eq!(load(server, &token).await.bytes, CONTENT);
    assert_eq!(setup.list().await[0]["has_password"], false);
    setup.server.stop().await;
}

async fn guesses(pool: &sqlx::SqlitePool) -> i64 {
    let guesses = sqlx::query_scalar("SELECT guesses FROM shares");
    guesses.fetch_one(pool).await.unwrap()
}

/// Whoever closes the page while the password is checked has not guessed wrong.
#[tokio::test]
async fn a_right_password_nobody_waits_for_is_given_back() {
    let setup = Setup::new("share-guess-dropped").await;
    let made = setup.protect(FILE, "sesame", Value::Null).await;
    let token = made.body["token"].as_str().unwrap().to_owned();
    let app = setup.server.app.clone();
    let pool = app.store.pool();
    let mut dropped = 0;
    for (password, left) in [("sesame", 0), ("wrong1", 1)] {
        let (app, token) = (app.clone(), token.clone());
        let asked = tokio::spawn(async move {
            let password = Some(password.to_owned().into());
            let now = common::people::now_ms();
            app.shares.open(&token, password, now).await.is_ok()
        });
        while guesses(&pool).await == 0 && !asked.is_finished() {
            tokio::task::yield_now().await;
        }
        asked.abort();
        dropped += usize::from(asked.await.is_err());
        // The next one waits for the place, so the one before is through then.
        let through = look_with(
            &setup.server,
            made.body["token"].as_str().unwrap(),
            json!("sesame"),
        );
        assert_eq!(through.await.status, 200);
        assert_eq!(guesses(&pool).await, left, "{password}");
    }
    assert_eq!(dropped, 2, "both were dropped in the middle");
    drop(app);
    setup.server.stop().await;
}

/// The last guess may be right, so nobody hears that the link is over before it was wrong.
#[tokio::test]
async fn the_last_guess_ends_a_link_only_once_it_was_wrong() {
    let setup = Setup::new("share-guess-last").await;
    let made = setup.protect(FILE, "sesame", Value::Null).await;
    let token = made.body["token"].as_str().unwrap().to_owned();
    let pool = setup.server.app.store.pool();
    // What the database holds while the last one is being checked. Set by hand: on a busy computer the
    // check itself is over before anybody has looked.
    setup.sql("UPDATE shares SET guesses = 20").await;
    assert_eq!(setup.list().await.len(), 1);
    let shares = &setup.server.app.shares;
    let others = shares.open(&token, None, common::people::now_ms()).await;
    assert!(matches!(
        others.err().unwrap(),
        hangar_backup_server::shares::ShareError::Password
    ));

    // And a right one does go through that state.
    setup.sql("UPDATE shares SET guesses = 19").await;
    setup.sql("CREATE TABLE seen (guesses INTEGER)").await;
    setup
        .sql(
            "CREATE TRIGGER see AFTER UPDATE OF guesses ON shares \
             BEGIN INSERT INTO seen VALUES (NEW.guesses); END",
        )
        .await;
    let right = look_with(&setup.server, &token, json!("sesame")).await;
    assert_eq!(right.status, 200);
    let seen = sqlx::query_scalar::<_, i64>("SELECT guesses FROM seen ORDER BY rowid");
    assert_eq!(seen.fetch_all(&pool).await.unwrap(), [20, 19]);
    setup.sql("DROP TRIGGER see").await;
    assert_eq!(guesses(&pool).await, 19);
    let wrong = look_with(&setup.server, &token, json!("wrong1")).await;
    assert_eq!(wrong.code(), "share_password");
    assert_gone(&setup.server, 1, &token).await;

    // As a server leaves it that was stopped in the middle of the last one.
    setup.sql("UPDATE shares SET guesses = 20").await;
    let right = look_with(&setup.server, &token, json!("sesame")).await;
    assert_eq!(right.code(), "share_gone");
    assert_gone(&setup.server, 1, &token).await;
    setup.server.stop().await;
}
