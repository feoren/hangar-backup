//! A running server and the requests of a browser and an agent.

// Not every test file uses all of it.
#![allow(dead_code)]

pub mod archives;
pub mod backups;
#[cfg(windows)]
pub mod closed;
pub mod fakes;
pub mod images;
pub mod passkeys;
pub mod people;
pub mod place;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::{Fingerprint, Invite};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::proxies::TrustedProxies;
use hangar_backup_server::serve;
use hangar_backup_server::store::Store;
use hangar_backup_server::tls::Identity;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub const PASSWORD: &str = "correct horse battery";

pub struct Server {
    pub app: Arc<App>,
    pub address: SocketAddr,
    pub tls: bool,
    pub fingerprint: Fingerprint,
    pub stop: oneshot::Sender<()>,
    pub running: JoinHandle<()>,
}

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: Value,
    /// The body as text.
    pub text: String,
    /// The body as it came.
    pub bytes: Vec<u8>,
}

impl Answer {
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or_default()
    }

    /// What the page and its browser send from now on: the session's cookie, and the secret in a
    /// header of its own. It stands wherever a cookie does, as the last one.
    pub fn cookie(&self) -> String {
        let line = self.header("set-cookie").expect("a cookie");
        let cookie = line.split(';').next().unwrap();
        with_secret(cookie, self.body["secret"].as_str().expect("a secret"))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then_some(value)
        })
    }
}

const SECRET_HEADER: &str = "\r\nx-hangar-backup-session: ";

pub fn with_secret(cookie: &str, secret: &str) -> String {
    format!("{cookie}{SECRET_HEADER}{secret}")
}

/// The cookie as any other service on the host gets it.
pub fn cookie_alone(cookie: &str) -> &str {
    cookie.split_once(SECRET_HEADER).unwrap().0
}

pub fn token_of(cookie: &str) -> &str {
    cookie_alone(cookie).split_once('=').unwrap().1
}

pub fn secret_of(cookie: &str) -> &str {
    cookie.split_once(SECRET_HEADER).unwrap().1
}

/// Where the server of a test keeps everything.
pub fn folder_of(test: &str) -> PathBuf {
    place::place("access").join(test)
}

/// The same, empty.
pub fn root(test: &str) -> PathBuf {
    let root = folder_of(test);
    let _ = std::fs::remove_dir_all(&root);
    root
}

impl Server {
    pub async fn start(test: &str) -> Self {
        Self::start_in(&root(test), true, Duration::from_millis(50)).await
    }

    pub async fn start_in(root: &Path, tls: bool, poll_hold: Duration) -> Self {
        Self::start_with(root, tls, None, poll_hold).await
    }

    pub async fn start_with(
        root: &Path,
        tls: bool,
        public_url: Option<&str>,
        poll_hold: Duration,
    ) -> Self {
        Self::start_fully(root, tls, public_url, poll_hold, |_| {}).await
    }

    /// With other times than usual.
    pub async fn start_changed(test: &str, change: impl FnOnce(&mut App)) -> Self {
        let hold = Duration::from_millis(50);
        Self::start_fully(&root(test), true, None, hold, change).await
    }

    pub async fn start_fully(
        root: &Path,
        tls: bool,
        public_url: Option<&str>,
        poll_hold: Duration,
        change: impl FnOnce(&mut App),
    ) -> Self {
        let config = Config {
            address: "127.0.0.1:0".parse().unwrap(),
            data: root.join("data"),
            config: root.join("config"),
            tls,
            public_url: public_url.map(str::to_owned),
            // Empty until a test puts programs there.
            agents: Some(root.join("agents")),
            trusted_proxies: TrustedProxies::default(),
        };
        let store = Store::open(&config.data, &config.config).await.unwrap();
        let identity = Identity::load_or_make(&config.config).unwrap();
        let fingerprint = identity.fingerprint();
        let listener = TcpListener::bind(config.address).await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut app = App::new(store, &config, tls.then_some(&identity))
            .await
            .unwrap();
        app.poll_hold = poll_hold;
        change(&mut app);
        let app = Arc::new(app);
        let (stop, stopped) = oneshot::channel::<()>();
        let server_config = tls.then(|| identity.server_config().unwrap());
        let running = tokio::spawn({
            let app = app.clone();
            async move {
                serve::serve(app, listener, server_config, async {
                    let _ = stopped.await;
                })
                .await;
            }
        });
        Self {
            app,
            address,
            tls,
            fingerprint,
            stop,
            running,
        }
    }

    pub async fn stop(self) {
        let _ = self.stop.send(());
        self.running.await.unwrap();
        // A thread that reads for an answer nobody waits for any more ends at its next piece.
        let mut app = self.app;
        for _ in 0..1000 {
            app = match Arc::try_unwrap(app) {
                Ok(app) => return app.store.close().await,
                Err(shared) => shared,
            };
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still shared");
    }

    /// Sends exactly these headers.
    pub async fn raw(&self, method: &str, path: &str, headers: &str, body: &str) -> Answer {
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{headers}\
             Content-Length: {}\r\n\r\n{body}",
            self.address,
            body.len()
        );
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let mut bytes = Vec::new();
        if self.tls {
            let client = hangar_backup_tls::client_config(self.fingerprint).unwrap();
            let name = "localhost".try_into().unwrap();
            let mut stream = tokio_rustls::TlsConnector::from(Arc::new(client))
                .connect(name, stream)
                .await
                .unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            // TLS keeps the last piece back until it is told that nothing follows.
            stream.flush().await.unwrap();
            let _ = stream.read_to_end(&mut bytes).await;
        } else {
            stream.write_all(request.as_bytes()).await.unwrap();
            stream.read_to_end(&mut bytes).await.unwrap();
        }
        let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
        let bytes = bytes[end + 4..].to_vec();
        // Programs are no text.
        let body = String::from_utf8_lossy(&bytes).into_owned();
        Answer {
            status: head.split(' ').nth(1).unwrap().parse().unwrap(),
            body: serde_json::from_str(&body).unwrap_or(Value::Null),
            head,
            text: body,
            bytes,
        }
    }

    /// As the web interface asks.
    pub async fn web(&self, method: &str, path: &str, cookie: &str, body: Value) -> Answer {
        let headers = format!(
            "x-hangar-backup: 1\r\nCookie: other=1; {cookie}\r\nContent-Type: application/json\r\n"
        );
        let path = format!("/api/v1{path}");
        self.raw(method, &path, &headers, &body.to_string()).await
    }

    pub async fn agent(&self, method: &str, path: &str, token: &str, body: Value) -> Answer {
        let headers = format!(
            "hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\n"
        );
        let path = format!("/agent/v1{path}");
        self.raw(method, &path, &headers, &body.to_string()).await
    }

    /// Sets the server up and returns the session, see [`Answer::cookie`].
    pub async fn set_up(&self) -> String {
        let code = self.app.admin.setup_code().unwrap();
        let body = json!({ "setup_code": code.to_lowercase(), "password": PASSWORD });
        let answer = self.web("POST", "/setup", "", body).await;
        assert_eq!(answer.status, 200);
        answer.cookie()
    }

    pub async fn log_in(&self, password: &str) -> Answer {
        self.web("POST", "/login", "", json!({ "password": password }))
            .await
    }

    pub async fn session_state(&self, cookie: &str) -> String {
        let answer = self.web("GET", "/session", cookie, Value::Null).await;
        assert_eq!(answer.status, 200);
        answer.body["state"].as_str().unwrap().to_owned()
    }

    pub async fn invite(&self, cookie: &str) -> Invite {
        let answer = self.web("POST", "/enrollments", cookie, Value::Null).await;
        assert_eq!(answer.status, 200);
        answer.body["invite"].as_str().unwrap().parse().unwrap()
    }
}

pub fn enrollment(code: &str) -> Value {
    json!({
        "code": code, "name": " Laptop ", "platform": "linux",
        "os_version": "Debian 13", "agent_version": "0.1.0"
    })
}
