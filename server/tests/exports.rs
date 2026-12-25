//! A backup to take along as one encrypted file: what is in it when the agent opens it, who gets it,
//! and that a ticket is for one file, once.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use hangar_backup_agent::{open_export, OpenExportError};
use hangar_backup_protocol::RunState;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

mod common;
use common::archives::*;
use common::backups::*;
use common::people::MEMBER_PASSWORD;
use common::*;

const EXPORT_PASSWORD: &str = "for the drawer at home";
const CONTENT: &[u8] = b"what is planned";
const CHUNK: usize = 1024 * 1024;
const CHUNKS: usize = 40;

struct Setup {
    server: Server,
    admin: String,
    snapshot: i64,
}

impl Setup {
    /// A small file and one that is far more than a connection holds on the way.
    async fn new(test: &str) -> Self {
        let server = Server::start_in(&root(test), false, Duration::from_millis(50)).await;
        let admin = server.set_up().await;
        let store = &server.app.store;
        let run = start(store, add_job(store, 1).await).await;
        put(store, run, CONTENT).await.unwrap();
        let chunks: Vec<_> = (0..CHUNKS).map(|index| vec![index as u8; CHUNK]).collect();
        for chunk in &chunks {
            put(store, run, chunk).await.unwrap();
        }
        let chunks: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
        let mut entries = home();
        entries.push(file("/home/me/Secret plan.txt", &[CONTENT]));
        entries.push(folder("/home/me/more"));
        entries.push(file("/home/me/more/large.bin", &chunks));
        store.put_page(run, 0, entries).await.unwrap();
        let ended = store.finish_run(run, end(RunState::Succeeded, 1)).await;
        ended.unwrap();
        Self {
            server,
            admin,
            snapshot: run.run,
        }
    }

    async fn ask(&self, who: &str, path: Value, password: &str) -> Answer {
        let body = json!({ "path": path, "password": password, "offset_minutes": 0 });
        let to = format!("/snapshots/{}/exports", self.snapshot);
        self.server.post(&to, who, body).await
    }

    async fn ticket(&self, path: Value) -> (String, String) {
        let made = self.ask(&self.admin, path, EXPORT_PASSWORD).await;
        assert_eq!(made.status, 200, "{}", made.text);
        assert_eq!(made.header("cache-control"), Some("no-store"));
        let text = |key: &str| made.body[key].as_str().unwrap().to_owned();
        (text("ticket"), text("name"))
    }

    /// As the browser does: with the cookie and without the secret of the page.
    async fn load(&self, ticket: &str, cookie: &str) -> Answer {
        let headers = match cookie {
            "" => String::new(),
            cookie => format!("Cookie: {cookie}\r\n"),
        };
        let path = format!("/api/v1/exports/{ticket}");
        self.server.raw("GET", &path, &headers, "").await
    }

    async fn load_own(&self, ticket: &str) -> Answer {
        self.load(ticket, cookie_alone(&self.admin)).await
    }

    async fn exported(&self) -> usize {
        let all = self.server.get("/activity", &self.admin).await.body;
        let all = all.as_array().unwrap().iter();
        all.filter(|entry| entry["deed"] == "exported").count()
    }
}

/// With the agent. The archive it wrote.
fn open(test: &str, file: &[u8], name: &str) -> Result<Vec<Value>, OpenExportError> {
    let folder = folder_of(test).join("opened");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(name);
    std::fs::write(&path, file).unwrap();
    let zip = open_export(&path, &folder, || Ok(EXPORT_PASSWORD.to_owned().into()))?;
    let expected = name.replace(".hbexport", ".zip");
    assert_eq!(zip.file_name().unwrap().to_str(), Some(expected.as_str()));
    Ok(read(&zip, None))
}

fn names(told: &[Value]) -> Vec<&str> {
    told.iter()
        .map(|one| one["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn what_is_taken_along_opens_with_its_password_and_with_nothing_else() {
    let test = "export";
    let setup = Setup::new(test).await;
    let (ticket, name) = setup.ticket(json!("/home/me")).await;
    assert_eq!(name, "me.hbexport");
    assert_eq!(setup.exported().await, 0);
    let loaded = setup.load_own(&ticket).await;
    assert_eq!(loaded.status, 200, "{}", loaded.text);
    for (header, value) in [
        ("content-type", "application/octet-stream"),
        (
            "content-disposition",
            "attachment; filename*=UTF-8''me.hbexport",
        ),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "no-store"),
    ] {
        assert_eq!(loaded.header(header), Some(value), "{header}");
    }
    assert_eq!(setup.exported().await, 1);
    let (file, whole) = joined(&loaded);
    assert!(whole);
    let holds = |part: &[u8]| file.windows(part.len()).any(|at| at == part);
    for secret in ["Secret plan", "large.bin", "what is planned"] {
        assert!(!holds(secret.as_bytes()), "{secret}");
    }
    let told = open(test, &file, &name).unwrap();
    // Not the four bytes of the signature alone: in 40 MiB of cipher text they come up by chance.
    let zip = std::fs::read(folder_of(test).join("opened/me.zip")).unwrap();
    assert!(zip.starts_with(b"PK\x03\x04"));
    assert!(!holds(&zip[..16]), "the archive lies there in the clear");
    let expected = ["me/", "me/Secret plan.txt", "me/more/", "me/more/large.bin"];
    assert_eq!(names(&told), expected);
    assert_eq!(told[3]["size"], CHUNK * CHUNKS);

    let cut = open(test, &file[..file.len() - 40_000], &name);
    assert!(matches!(cut, Err(OpenExportError::Open(_))));
    let left = std::fs::read_dir(folder_of(test).join("opened")).unwrap();
    assert_eq!(left.count(), 1, "only the export itself");

    // Everything. The archive has the names and times of the plain one.
    let (ticket, name) = setup.ticket(Value::Null).await;
    assert_eq!(name, format!("backup-{}.hbexport", setup.snapshot));
    let (file, _) = joined(&setup.load_own(&ticket).await);
    let told = open(test, &file, &name).unwrap();
    let zip = format!("/snapshots/{}/zip", setup.snapshot);
    let (plain, _) = joined(&setup.server.get(&zip, &setup.admin).await);
    let path = folder_of(test).join("plain.zip");
    std::fs::write(&path, plain).unwrap();
    assert_eq!(told, read(&path, None));
    setup.server.stop().await;
}

#[tokio::test]
async fn a_ticket_is_for_the_browser_that_asked_once_and_for_a_minute() {
    let setup = Setup::new("export-ticket").await;
    let server = &setup.server;
    let everything = json!("/home/me/more");
    let signed_out = (401, "signed_out");
    let refused = setup.load_own("none").await;
    assert_eq!((refused.status, refused.code()), signed_out);

    let other = server.log_in(PASSWORD).await.cookie();
    for cookie in ["", cookie_alone(&other), "hangar_backup=x"] {
        let (ticket, _) = setup.ticket(everything.clone()).await;
        let refused = setup.load(&ticket, cookie).await;
        assert_eq!((refused.status, refused.code()), signed_out, "{cookie}");
        // It was used up with that.
        let refused = setup.load_own(&ticket).await;
        assert_eq!((refused.status, refused.code()), signed_out);
    }
    let (ticket, _) = setup.ticket(everything.clone()).await;
    assert_eq!(setup.load_own(&ticket).await.status, 200);
    assert_eq!(setup.load_own(&ticket).await.status, 401);

    let (ticket, _) = setup.ticket(everything.clone()).await;
    let exports = &server.app.exports;
    let now = common::people::now_ms();
    exports.tidy(now + 30_000);
    assert_eq!(setup.load_own(&ticket).await.status, 200);
    let (ticket, _) = setup.ticket(everything.clone()).await;
    exports.tidy(now + 90_000);
    assert_eq!(setup.load_own(&ticket).await.status, 401);
    let (ticket, _) = setup.ticket(everything.clone()).await;
    assert!(exports.redeem(&ticket, now + 90_000).is_none());

    // Of so many that nobody loads, the oldest goes.
    let (first, _) = setup.ticket(everything.clone()).await;
    let (second, _) = setup.ticket(everything.clone()).await;
    for _ in 0..7 {
        setup.ticket(everything.clone()).await;
    }
    assert_eq!(setup.load_own(&first).await.status, 401);
    assert_eq!(setup.load_own(&second).await.status, 200);

    // Without the end that only HTTP/1.1 tells, a broken download would look like a whole one.
    let (ticket, _) = setup.ticket(everything.clone()).await;
    let old = format!(
        "GET /api/v1/exports/{ticket} HTTP/1.0\r\nHost: x\r\nCookie: {}\r\n\r\n",
        cookie_alone(&setup.admin)
    );
    let mut stream = tokio::net::TcpStream::connect(server.address)
        .await
        .unwrap();
    stream.write_all(old.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8_lossy(&answer);
    assert!(answer.contains(" 505 "), "{answer}");

    // Signing out ends it as well.
    let (ticket, _) = setup.ticket(everything).await;
    server.post("/logout", &setup.admin, json!({})).await;
    assert_eq!(setup.load_own(&ticket).await.status, 401);
    setup.server.stop().await;
}

#[tokio::test]
async fn what_cannot_be_taken_along_is_said_before_there_is_a_ticket() {
    let setup = Setup::new("export-refused").await;
    let server = &setup.server;
    let all = || Value::Null;
    let long = "x".repeat(1001);
    for (path, password, status, code) in [
        (all(), "too short", 422, "password_length"),
        (all(), long.as_str(), 422, "password_length"),
        (all(), "password123", 422, "password_common"),
        (json!("/home/none"), EXPORT_PASSWORD, 404, "not_found"),
        (
            json!("/home/me/Secret plan.txt"),
            EXPORT_PASSWORD,
            404,
            "not_found",
        ),
    ] {
        let refused = setup.ask(&setup.admin, path, password).await;
        assert_eq!((refused.status, refused.code()), (status, code));
        assert!(!refused.text.contains("/home"));
    }
    let body = json!({ "password": EXPORT_PASSWORD });
    let none = server.post("/snapshots/999/exports", &setup.admin, body);
    assert_eq!(none.await.status, 404);
    let (_, anna) = server.member(&setup.admin, "Anna", &[1]).await;
    let refused = setup.ask(&anna, all(), EXPORT_PASSWORD).await;
    assert_eq!((refused.status, refused.code()), (403, "admin_only"));
    let own = server.post(
        "/login",
        "",
        json!({ "name": "Anna", "password": MEMBER_PASSWORD }),
    );
    let own = own.await.cookie();
    let (ticket, _) = setup.ticket(all()).await;
    assert_eq!(setup.load(&ticket, cookie_alone(&own)).await.status, 401);

    let pool = server.app.store.pool();
    let statement = "UPDATE jobs SET settings = json_set(settings, '$.image', json('{}'))";
    sqlx::query(statement).execute(&pool).await.unwrap();
    let refused = setup.ask(&setup.admin, all(), EXPORT_PASSWORD).await;
    assert_eq!((refused.status, refused.code()), (409, "content"));
    assert_eq!(setup.exported().await, 0);
    setup.server.stop().await;
}

/// Damage on the server ends the file without its end, so nobody takes it for a whole one.
#[tokio::test]
async fn a_backup_that_cannot_be_read_makes_no_whole_export() {
    let test = "export-damaged";
    let setup = Setup::new(test).await;
    let (ticket, name) = setup.ticket(Value::Null).await;
    let chunks = folder_of(test).join("data/chunks");
    for stored in tree(&chunks).into_keys().map(|name| chunks.join(name)) {
        if stored.is_file() && std::fs::metadata(&stored).unwrap().len() > 0 {
            let len = std::fs::metadata(&stored).unwrap().len();
            std::fs::write(&stored, vec![0x5a; usize::try_from(len).unwrap()]).unwrap();
        }
    }
    let (file, whole) = joined(&setup.load_own(&ticket).await);
    assert!(!whole);
    assert!(open(test, &file, &name).is_err());
    setup.server.stop().await;
}

const LOG_OF: &str = "HANGAR_BACKUP_TEST_EXPORT_LOG";

/// Run once more as a process of its own, whose output is the log.
#[tokio::test]
async fn the_log_and_the_activity_have_no_secret_and_no_name() {
    if std::env::var_os(LOG_OF).is_some() {
        let setup = Setup::new("export-log").await;
        let (ticket, _) = setup.ticket(json!("/home/me/more")).await;
        setup.load(&ticket, "").await;
        println!("ticket of the test: {ticket}");
        let (ticket, _) = setup.ticket(json!("/home/me/more")).await;
        println!("ticket of the test: {ticket}");
        for stored in tree(&folder_of("export-log").join("data/chunks")).into_keys() {
            let stored = folder_of("export-log").join("data/chunks").join(stored);
            if stored.is_file() {
                std::fs::write(&stored, b"damaged").unwrap();
            }
        }
        setup.load_own(&ticket).await;
        let all = setup.server.get("/activity", &setup.admin).await.text;
        assert!(!all.contains("more") && !all.contains(&ticket), "{all}");
        return setup.server.stop().await;
    }
    let ran = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "the_log_and_the_activity_have_no_secret_and_no_name",
            "--exact",
        ])
        .arg("--nocapture")
        .env(LOG_OF, "1")
        .output()
        .unwrap();
    let log = [ran.stdout, ran.stderr].map(|part| String::from_utf8_lossy(&part).into_owned());
    let log = log.concat();
    assert!(ran.status.success(), "{log}");
    assert!(log.contains("a download breaks off"), "{log}");
    let (told, log): (Vec<_>, Vec<_>) = log
        .lines()
        .partition(|line| line.starts_with("ticket of the test: "));
    assert_eq!(told.len(), 2);
    let tickets = told.iter().map(|line| line.rsplit(' ').next().unwrap());
    let log = log.join("\n");
    for secret in tickets.chain([EXPORT_PASSWORD, "large.bin", "home/me", "Secret"]) {
        assert!(!log.contains(secret), "{secret} in {log}");
    }
}

#[allow(dead_code)]
#[path = "../../agent/tests/support/real.rs"]
mod real;

/// The agent starts only in a folder that others cannot change; below the test folders they could.
fn settings(dir: &Path) -> hangar_backup_agent::Settings {
    #[cfg(windows)]
    if dir.exists() {
        closed::close_to_others(dir);
    }
    hangar_backup_agent::Settings::new(dir.to_owned())
}

/// A backup counts only when it comes back: from the disk through the agent, the server, the export and
/// the agent again to the same files.
#[tokio::test(flavor = "multi_thread")]
async fn files_come_back_from_an_export_as_they_were() {
    let test = "export-real";
    let root = root(test);
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let files = root.join("files");
    let large: Vec<u8> = (0..3_000_000_u32)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let written: [(&str, &[u8], u64); 4] = [
        ("Größe 日本.txt", b"content", 1_500_000_000),
        ("deep/er/large.bin", &large, 1_600_000_001),
        ("empty", b"", 1_000_000_000),
        ("just.bin", &large[..64 * 1024], 1_700_000_000),
    ];
    for (name, content, seconds) in written {
        let path = files.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        let time = std::time::UNIX_EPOCH + Duration::from_secs(seconds);
        file.set_modified(time).unwrap();
    }
    std::fs::create_dir_all(files.join("hollow")).unwrap();
    let source = hangar_backup_agent::paths::to_protocol(&files).unwrap();

    let backing_up = real::Server::start(&root, "127.0.0.1:0").await;
    let computer = root.join("computer");
    std::fs::create_dir_all(&computer).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let own = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(&computer, own).unwrap();
    }
    backing_up.connect(&computer).await;
    let settings = settings(&computer.join("agent"));
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let agent = tokio::spawn(async move {
        hangar_backup_agent::run(&settings, async {
            let _ = stopped.await;
        })
        .await
    });
    let job = backing_up.job(vec![source.clone()], Vec::new()).await;
    let snapshot = backing_up.back_up(job).await;
    let _ = stop.send(());
    agent.await.unwrap().unwrap();
    backing_up.stop().await;

    // The same server, for a browser.
    let folder = root.join("server");
    let server = Server::start_in(&folder, false, Duration::from_millis(50)).await;
    let admin = server.set_up().await;
    let setup = Setup {
        server,
        admin,
        snapshot,
    };
    let (ticket, name) = setup.ticket(json!(source)).await;
    let (file, whole) = joined(&setup.load_own(&ticket).await);
    assert!(whole);
    setup.server.stop().await;

    let there: BTreeMap<String, (Value, Value)> = open(test, &file, &name)
        .unwrap()
        .into_iter()
        .map(|one| {
            let name = one["name"].as_str().unwrap().to_owned();
            (name, (one["sha256"].clone(), one["utc"].clone()))
        })
        .collect();
    for (name, content, seconds) in written {
        let sha256 = hangar_backup_protocol::ChunkId::of(content).to_string();
        let expected = (json!(sha256), json!(seconds));
        assert_eq!(there[&format!("files/{name}")], expected, "{name}");
    }
    for folder in ["files/", "files/hollow/", "files/deep/", "files/deep/er/"] {
        assert!(there.contains_key(folder), "{folder}");
    }
    assert_eq!(there.len(), 8);
}
