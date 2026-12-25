//! The heartbeat for a monitoring service: it comes while the store works and only then, says
//! nothing about this server, and its address stays out of the log.

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hangar_backup_server::heartbeat::Heartbeat;
use hangar_backup_server::store::faults::{fill_disk, free_disk};
use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::Connection as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

mod common;
use common::{folder_of, Server};

const SECRET: &str = "5ec2e7-token";
const EVERY: Duration = Duration::from_millis(50);
/// Many times [`EVERY`].
const WHILE: Duration = Duration::from_millis(600);
/// For what has to happen, however busy the machine is.
const PATIENCE: Duration = Duration::from_secs(30);

/// A monitoring service on this machine.
#[derive(Clone)]
struct Service {
    port: u16,
    got: Arc<Mutex<Vec<String>>>,
    /// `None`: takes the request and never answers.
    answer: Arc<Mutex<Option<String>>>,
}

impl Service {
    async fn start(answer: Option<&str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Self {
            port: listener.local_addr().unwrap().port(),
            got: Arc::default(),
            answer: Arc::new(Mutex::new(answer.map(str::to_owned))),
        };
        let own = service.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let own = own.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\n") {
                        match stream.read_u8().await {
                            // The beginning of TLS, which this one does not speak.
                            Ok(0x16) => return,
                            Ok(byte) => request.push(byte),
                            Err(_) => return,
                        }
                    }
                    let request = String::from_utf8(request).unwrap();
                    own.got.lock().unwrap().push(request);
                    let answer = own.answer.lock().unwrap().clone();
                    match answer {
                        Some(answer) => drop(stream.write_all(answer.as_bytes()).await),
                        // Until the server gives up.
                        None => drop(stream.read_u8().await),
                    }
                });
            }
        });
        service
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/api/push/{SECRET}?status=up", self.port)
    }

    fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }

    /// Waits for so many more.
    async fn gets(&self, more: usize) {
        let goal = self.count() + more;
        until(|| self.count() >= goal).await;
    }

    /// None comes any more, once the one that may be on its way has arrived.
    async fn gets_nothing(&self) {
        tokio::time::sleep(WHILE).await;
        let before = self.count();
        tokio::time::sleep(WHILE).await;
        assert_eq!(self.count(), before);
    }
}

async fn until(done: impl Fn() -> bool) {
    let begin = Instant::now();
    while !done() {
        assert!(begin.elapsed() < PATIENCE, "it never happened");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const FINE: Option<&str> = Some("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK");

fn fast(url: &str) -> Heartbeat {
    let get = |name: &str| (name == "HANGAR_BACKUP_HEARTBEAT_URL").then(|| url.to_owned());
    let mut heartbeat = Heartbeat::read(get).unwrap().unwrap();
    heartbeat.every = EVERY;
    heartbeat.rest = EVERY;
    heartbeat
}

async fn server(test: &str, heartbeat: Heartbeat) -> Server {
    Server::start_changed(test, |app| app.heartbeat = Some(heartbeat)).await
}

#[tokio::test]
async fn they_come_again_and_again_and_say_nothing_about_the_server() {
    let service = Service::start(FINE).await;
    let server = server("heartbeat-regular", fast(&service.url())).await;
    service.gets(4).await;
    let request = service.got.lock().unwrap()[0].to_lowercase();
    let mut lines: Vec<_> = request.trim_end().lines().collect();
    lines[1..].sort_unstable();
    let port = service.port;
    assert_eq!(
        lines,
        [
            format!("get /api/push/{SECRET}?status=up http/1.1"),
            format!("host: 127.0.0.1:{port}"),
            "user-agent: hangar-backup-server".to_owned(),
        ]
    );
    let left = std::fs::read_dir(folder_of("heartbeat-regular").join("data/chunks/tmp"));
    server.stop().await;
    // At most the one that was being written.
    assert!(left.unwrap().count() <= 1);
    service.gets_nothing().await;
}

#[tokio::test]
async fn none_comes_while_the_disk_takes_nothing() {
    let service = Service::start(FINE).await;
    let server = server("heartbeat-disk", fast(&service.url())).await;
    let data = folder_of("heartbeat-disk").join("data");
    service.gets(1).await;

    fill_disk(&data, 0);
    service.gets_nothing().await;
    free_disk(&data);
    service.gets(2).await;

    let (chunks, away) = (data.join("chunks/tmp"), data.join("chunks/away"));
    // Fails on Windows while a file in it is open.
    let rename = |from: &Path, to: &Path| std::fs::rename(from, to).is_ok();
    until(|| rename(&chunks, &away)).await;
    service.gets_nothing().await;
    until(|| rename(&away, &chunks)).await;
    service.gets(2).await;
    server.stop().await;
}

#[tokio::test]
async fn none_comes_while_the_database_is_broken() {
    let service = Service::start(FINE).await;
    let server = server("heartbeat-database", fast(&service.url())).await;
    service.gets(1).await;
    let pool = server.app.store.pool();
    let rename = |sql: &'static str| sqlx::query(sql).execute(&pool);
    rename("ALTER TABLE meta RENAME TO lost").await.unwrap();
    service.gets_nothing().await;
    rename("ALTER TABLE lost RENAME TO meta").await.unwrap();
    service.gets(2).await;
    server.stop().await;
}

#[tokio::test]
async fn none_comes_while_the_database_hangs() {
    let service = Service::start(FINE).await;
    let mut heartbeat = fast(&service.url());
    heartbeat.store_limit = Duration::from_millis(500);
    let server = server("heartbeat-locked", heartbeat).await;
    service.gets(1).await;
    // Another program that writes to the database and does not end.
    let file = folder_of("heartbeat-locked").join("data/hangar-backup.db");
    let options = SqliteConnectOptions::new().filename(file);
    let options = options.busy_timeout(PATIENCE);
    let mut other = SqliteConnection::connect_with(&options).await.unwrap();
    let other_write = sqlx::query("BEGIN IMMEDIATE").execute(&mut other);
    other_write.await.unwrap();
    service.gets_nothing().await;
    sqlx::query("ROLLBACK").execute(&mut other).await.unwrap();
    other.close().await.unwrap();
    service.gets(2).await;
    server.stop().await;
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let elsewhere = Service::start(FINE).await;
    let answer = format!(
        "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\n\r\n",
        elsewhere.url()
    );
    let service = Service::start(Some(&answer)).await;
    let server = server("heartbeat-redirect", fast(&service.url())).await;
    // It is tried again, and never elsewhere.
    service.gets(3).await;
    assert_eq!(elsewhere.count(), 0);
    server.stop().await;
}

#[tokio::test]
async fn a_service_that_never_answers_holds_nothing_up() {
    let service = Service::start(None).await;
    let mut heartbeat = fast(&service.url());
    heartbeat.service_limit = Duration::from_millis(100);
    let impatient = server("heartbeat-hangs", heartbeat).await;
    // Given up each time, and tried again.
    service.gets(3).await;
    let answer = impatient.web("GET", "/session", "", Value::Null).await;
    assert_eq!(answer.status, 200);
    impatient.stop().await;

    // With the usual limit the end of the server does not wait for it either.
    let patient = server("heartbeat-hangs-long", fast(&service.url())).await;
    service.gets(1).await;
    let begin = Instant::now();
    patient.stop().await;
    assert!(begin.elapsed() < Duration::from_secs(15), "limit is 30");
}

/// In a process of its own, whose whole output is the log.
const LOG_OF: &str = "HEARTBEAT_LOG_OF";

#[tokio::test]
async fn the_log_names_a_trouble_once_and_never_the_address() {
    if let Ok(url) = std::env::var(LOG_OF) {
        let server = server("heartbeat-log", fast(&url)).await;
        // Windows takes two seconds to say that a port is closed.
        tokio::time::sleep(Duration::from_secs(6)).await;
        fill_disk(&folder_of("heartbeat-log").join("data"), 0);
        tokio::time::sleep(Duration::from_secs(4)).await;
        return server.stop().await;
    }
    let refusing =
        Service::start(Some("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")).await;
    let garbled = Service::start(Some("no HTTP\r\n\r\n")).await;
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    };
    let mut children = Vec::new();
    for url in [
        refusing.url(),
        garbled.url(),
        garbled.url().replace("http:", "https:"),
        format!("http://127.0.0.1:{closed}/{SECRET}"),
        // No name server is asked for this one, and it is on the internet.
        format!("http://192.0.2.7/{SECRET}"),
    ] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "the_log_names_a_trouble_once_and_never_the_address",
                "--nocapture",
            ])
            .env(LOG_OF, &url);
        // All at once: each takes ten seconds.
        let output = tokio::task::spawn_blocking(move || child.output());
        children.push((url, output));
    }
    for (url, output) in children {
        let output = output.await.unwrap().unwrap();
        let log = [output.stdout, output.stderr].concat();
        let log = String::from_utf8(log).unwrap();
        assert!(output.status.success(), "{log}");
        let host = url.split('/').nth(2).unwrap();
        for part in [SECRET, host, host.split(':').next().unwrap()] {
            assert!(!log.contains(part), "{log}");
        }
        let lines = |text| log.lines().filter(|line| line.contains(text)).count();
        assert_eq!(lines("did not take a heartbeat"), 1, "{url}: {log}");
        assert_eq!(lines("no heartbeat goes out"), 1, "{log}");
    }
    assert!(refusing.count() > 1, "it was tried more than once");
}

fn program(test: &str) -> Command {
    let root = common::root(test);
    let mut program = Command::new(env!("CARGO_BIN_EXE_hangar-backup-server"));
    program
        .env("HANGAR_BACKUP_DATA", root.join("data"))
        .env("HANGAR_BACKUP_CONFIG", root.join("config"))
        .env("HANGAR_BACKUP_PORT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    program
}

#[test]
fn a_wrong_setting_stops_the_start_before_anything_is_made() {
    let url = format!("ftp://monitor.example/{SECRET}");
    for (name, value) in [
        ("HANGAR_BACKUP_HEARTBEAT_URL", url.as_str()),
        ("HANGAR_BACKUP_HEARTBEAT_SECONDS", "5"),
    ] {
        let output = program("heartbeat-wrong").env(name, value).output();
        let output = output.unwrap();
        assert!(!output.status.success());
        let told = String::from_utf8(output.stderr).unwrap();
        assert!(told.contains(name), "{told}");
        assert!(!told.contains(SECRET) && !told.contains("example"));
        assert!(!folder_of("heartbeat-wrong").join("data").exists());
    }
}

#[test]
fn the_start_says_how_often_but_not_where() {
    let mut child = program("heartbeat-start")
        .env(
            "HANGAR_BACKUP_HEARTBEAT_URL",
            format!("https://monitor.example/{SECRET}"),
        )
        .spawn()
        .unwrap();
    let mut told = String::new();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    // The setup code is the last thing a new server says.
    while !told.contains("setup code") && output.read_line(&mut told).unwrap() > 0 {}
    child.kill().unwrap();
    child.wait().unwrap();
    let errors = child.stderr.take().unwrap();
    BufReader::new(errors).read_to_string(&mut told).unwrap();
    assert!(told.contains("every 300 seconds"), "{told}");
    assert!(!told.contains(SECRET) && !told.contains("example"));
}
