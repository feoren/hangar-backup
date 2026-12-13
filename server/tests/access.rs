//! Sign-in and devices over real TLS connections, as a browser and an agent see them.

use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::{Fingerprint, Invite};
use hangar_backup_server::admin::{SESSION_IDLE_MS, SESSION_LIFE_MS};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::devices::INVITE_LIFE_MS;
use hangar_backup_server::serve;
use hangar_backup_server::store::Store;
use hangar_backup_server::tls::Identity;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const PASSWORD: &str = "correct horse battery";

struct Server {
    app: Arc<App>,
    address: SocketAddr,
    tls: bool,
    fingerprint: Fingerprint,
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

struct Answer {
    status: u16,
    head: String,
    body: Value,
}

impl Answer {
    fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or_default()
    }

    /// The session cookie as the browser sends it back.
    fn cookie(&self) -> String {
        let line = self.header("set-cookie").expect("a cookie");
        line.split(';').next().unwrap().to_owned()
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then_some(value)
        })
    }
}

fn root(test: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/.tmp/access")
        .join(test);
    let _ = std::fs::remove_dir_all(&root);
    root
}

impl Server {
    async fn start(test: &str) -> Self {
        Self::start_in(&root(test), true, Duration::from_millis(50)).await
    }

    async fn start_in(root: &Path, tls: bool, poll_hold: Duration) -> Self {
        Self::start_with(root, tls, None, poll_hold).await
    }

    async fn start_with(
        root: &Path,
        tls: bool,
        public_url: Option<&str>,
        poll_hold: Duration,
    ) -> Self {
        let config = Config {
            address: "127.0.0.1:0".parse().unwrap(),
            data: root.join("data"),
            config: root.join("config"),
            tls,
            public_url: public_url.map(str::to_owned),
        };
        let store = Store::open(&config.data, &config.config).await.unwrap();
        let identity = Identity::load_or_make(&config.config).unwrap();
        let fingerprint = identity.fingerprint();
        let listener = TcpListener::bind(config.address).await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut app = App::new(store, &config, tls.then_some(fingerprint))
            .await
            .unwrap();
        app.poll_hold = poll_hold;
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

    async fn stop(self) {
        let _ = self.stop.send(());
        self.running.await.unwrap();
        let app = Arc::try_unwrap(self.app).map_err(|_| "still shared");
        app.unwrap().store.close().await;
    }

    /// Sends exactly these headers.
    async fn raw(&self, method: &str, path: &str, headers: &str, body: &str) -> Answer {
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
            let _ = stream.read_to_end(&mut bytes).await;
        } else {
            stream.write_all(request.as_bytes()).await.unwrap();
            stream.read_to_end(&mut bytes).await.unwrap();
        }
        let text = String::from_utf8(bytes).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        Answer {
            status: head.split(' ').nth(1).unwrap().parse().unwrap(),
            head: head.to_owned(),
            body: serde_json::from_str(body).unwrap_or(Value::Null),
        }
    }

    /// As the web interface asks.
    async fn web(&self, method: &str, path: &str, cookie: &str, body: Value) -> Answer {
        let headers = format!(
            "x-hangar-backup: 1\r\nCookie: other=1; {cookie}\r\nContent-Type: application/json\r\n"
        );
        let path = format!("/api/v1{path}");
        self.raw(method, &path, &headers, &body.to_string()).await
    }

    async fn agent(&self, method: &str, path: &str, token: &str, body: Value) -> Answer {
        let headers = format!(
            "hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\n"
        );
        let path = format!("/agent/v1{path}");
        self.raw(method, &path, &headers, &body.to_string()).await
    }

    /// Sets the server up and returns the session cookie.
    async fn set_up(&self) -> String {
        let code = self.app.admin.setup_code().unwrap();
        let body = json!({ "setup_code": code.to_lowercase(), "password": PASSWORD });
        let answer = self.web("POST", "/setup", "", body).await;
        assert_eq!(answer.status, 204);
        answer.cookie()
    }

    async fn log_in(&self, password: &str) -> Answer {
        self.web("POST", "/login", "", json!({ "password": password }))
            .await
    }

    async fn session_state(&self, cookie: &str) -> String {
        let answer = self.web("GET", "/session", cookie, Value::Null).await;
        assert_eq!(answer.status, 200);
        answer.body["state"].as_str().unwrap().to_owned()
    }

    async fn invite(&self, cookie: &str) -> Invite {
        let answer = self.web("POST", "/enrollments", cookie, Value::Null).await;
        assert_eq!(answer.status, 200);
        answer.body["invite"].as_str().unwrap().parse().unwrap()
    }
}

fn enrollment(code: &str) -> Value {
    json!({
        "code": code, "name": " Laptop ", "platform": "linux",
        "os_version": "Debian 13", "agent_version": "0.1.0"
    })
}

#[tokio::test]
async fn setting_up_signs_in_and_works_once() {
    let server = Server::start("setup").await;
    assert_eq!(server.session_state("").await, "setup");
    assert_eq!(server.log_in(PASSWORD).await.code(), "not_set_up");
    let code = server.app.admin.setup_code().unwrap().to_string();
    let set_up = |code: &str, password: &str| {
        let body = json!({ "setup_code": code, "password": password });
        server.web("POST", "/setup", "", body)
    };
    assert_eq!(set_up("AAAA-AAAA", PASSWORD).await.code(), "wrong_code");
    assert_eq!(set_up(&code, "too short").await.code(), "password_length");
    let answer = set_up(&code, PASSWORD).await;
    let cookie = answer.header("set-cookie").unwrap();
    for part in ["HttpOnly", "SameSite=Strict", "Secure", "Path=/"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(server.session_state(&answer.cookie()).await, "signed_in");
    assert_eq!(server.session_state("").await, "signed_out");
    let again = set_up(&code, "another password").await;
    assert_eq!((again.status, again.code()), (409, "already_set_up"));
    assert_eq!(
        server.log_in("another password").await.code(),
        "wrong_password"
    );
    assert_eq!(server.log_in(PASSWORD).await.status, 204);
}

#[tokio::test]
async fn two_setups_at_once_leave_one_password() {
    let server = Server::start("setup-race").await;
    let code = server.app.admin.setup_code().unwrap().to_string();
    let set_up = |password: &str| {
        let body = json!({ "setup_code": code, "password": password });
        server.web("POST", "/setup", "", body)
    };
    let (one, two) = tokio::join!(set_up("first password"), set_up("second password"));
    let mut status = [one.status, two.status];
    status.sort();
    assert_eq!(status, [204, 409]);
}

#[tokio::test]
async fn without_a_session_or_the_header_nothing_opens() {
    let server = Server::start("closed").await;
    let cookie = server.set_up().await;
    for (method, path) in [
        ("POST", "/logout"),
        ("POST", "/password"),
        ("POST", "/recovery-key"),
        ("POST", "/recovery-key/saved"),
        ("GET", "/devices"),
        ("PATCH", "/devices/1"),
        ("DELETE", "/devices/1"),
        ("POST", "/enrollments"),
    ] {
        for cookie in ["", "hangar_backup_session=", "hangar_backup_session=abc"] {
            let answer = server.web(method, path, cookie, Value::Null).await;
            assert_eq!(
                (answer.status, answer.code()),
                (401, "signed_out"),
                "{path}"
            );
        }
        if method != "GET" {
            let headers = format!("Cookie: {cookie}\r\nContent-Type: application/json\r\n");
            let path = format!("/api/v1{path}");
            let answer = server.raw(method, &path, &headers, "{}").await;
            assert_eq!((answer.status, answer.code()), (403, "header"), "{path}");
        }
    }
    let answer = server.raw("POST", "/api/v1/login", "", "{}").await;
    assert_eq!(answer.code(), "header");
}

#[tokio::test]
async fn a_session_ends_by_signing_out_and_by_time() {
    let server = Server::start("sessions").await;
    let cookie = server.set_up().await;
    let token = cookie.split_once('=').unwrap().1;
    let answer = server.web("POST", "/logout", &cookie, Value::Null).await;
    assert!(answer.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(server.session_state(&cookie).await, "signed_out");

    let admin = &server.app.admin;
    let sign_in = || admin.log_in(PASSWORD.to_owned().into(), 0);
    assert!(admin.session(token, 0).await.is_err());
    let idle = sign_in().await.unwrap();
    assert!(admin.session(&idle, SESSION_IDLE_MS).await.is_err());
    let used = sign_in().await.unwrap();
    let mut now = 0;
    while now + SESSION_IDLE_MS / 2 < SESSION_LIFE_MS {
        now += SESSION_IDLE_MS / 2;
        assert!(admin.session(&used, now).await.is_ok(), "{now}");
    }
    assert!(admin.session(&used, SESSION_LIFE_MS).await.is_err());
}

#[tokio::test]
async fn a_new_password_ends_the_other_sessions() {
    let server = Server::start("password").await;
    let cookie = server.set_up().await;
    let other = server.log_in(PASSWORD).await.cookie();
    let change = |old: &str, new: &str| {
        let body = json!({ "old": old, "new": new });
        server.web("POST", "/password", &cookie, body)
    };
    let new = "a whole new password";
    assert_eq!(change("wrong password", new).await.code(), "wrong_password");
    assert_eq!(change(PASSWORD, "short").await.code(), "password_length");
    assert_eq!(change(PASSWORD, new).await.status, 204);
    assert_eq!(server.session_state(&cookie).await, "signed_in");
    assert_eq!(server.session_state(&other).await, "signed_out");
    assert_eq!(server.log_in(PASSWORD).await.code(), "wrong_password");
    assert_eq!(server.log_in(new).await.status, 204);
}

#[tokio::test]
async fn guessing_is_stopped_also_for_the_right_password() {
    let server = Server::start("guessing").await;
    let cookie = server.set_up().await;
    let guesses = (0..15).map(|_| server.log_in("wrong password"));
    let mut status = Vec::new();
    for guess in futures(guesses).await {
        status.push(guess.status);
    }
    status.sort();
    assert_eq!(status, [vec![403; 10], vec![429; 5]].concat());
    let blocked = server.log_in(PASSWORD).await;
    assert_eq!((blocked.status, blocked.code()), (429, "too_many_attempts"));
    let wait: u64 = blocked.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=601).contains(&wait));
    assert_eq!(server.session_state(&cookie).await, "signed_in");
}

/// All at once.
async fn futures(list: impl Iterator<Item = impl Future<Output = Answer>>) -> Vec<Answer> {
    let mut list: Vec<_> = list.map(Box::pin).collect();
    let mut done: Vec<Option<Answer>> = list.iter().map(|_| None).collect();
    std::future::poll_fn(move |context| {
        for (future, done) in list.iter_mut().zip(&mut done) {
            if done.is_none() {
                if let std::task::Poll::Ready(answer) = future.as_mut().poll(context) {
                    *done = Some(answer);
                }
            }
        }
        if done.iter().all(Option::is_some) {
            std::task::Poll::Ready(done.iter_mut().filter_map(Option::take).collect())
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

/// Requests that fail without a secret being checked must not wipe out the failures.
#[tokio::test]
async fn no_other_request_resets_the_limit() {
    let server = Server::start("reset").await;
    // Before the setup: guessing the setup code, with sign-ins in between.
    let set_up = || {
        let body = json!({ "setup_code": "WRONG", "password": PASSWORD });
        server.web("POST", "/setup", "", body)
    };
    for _ in 0..10 {
        assert_eq!(set_up().await.code(), "wrong_code");
        if server.log_in(PASSWORD).await.status == 429 {
            break;
        }
    }
    assert_eq!(set_up().await.status, 429);
    drop(server);

    let server = Server::start("reset-password").await;
    let cookie = server.set_up().await;
    let code = server.invite(&cookie).await.code;
    for round in 0..9 {
        assert_eq!(server.log_in("wrong password").await.status, 403);
        let mut nameless = enrollment(&code);
        nameless["name"] = "".into();
        let answer = server.agent("POST", "/enroll", "", nameless).await;
        assert_eq!(answer.code(), "name", "{round}");
        let body = json!({ "setup_code": "x", "password": PASSWORD });
        let answer = server.web("POST", "/setup", "", body).await;
        assert_eq!(answer.code(), "already_set_up");
        let body = json!({ "old": "x", "new": "short" });
        let answer = server.web("POST", "/password", &cookie, body).await;
        assert_eq!(answer.code(), "password_length");
    }
    let answer = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    assert_eq!(answer.status, 200);
    assert_eq!(server.log_in("wrong password").await.status, 403);
    assert_eq!(server.log_in("wrong password").await.status, 429);
}

#[tokio::test]
async fn every_question_for_a_secret_is_limited() {
    let server = Server::start("limited").await;
    let cookie = server.set_up().await;
    for _ in 0..10 {
        let body = json!({ "password": "wrong password" });
        let answer = server.web("POST", "/recovery-key", &cookie, body).await;
        assert_eq!(answer.status, 403);
    }
    let body = json!({ "password": PASSWORD });
    let answer = server.web("POST", "/recovery-key", &cookie, body).await;
    assert_eq!(answer.status, 429);
    let body = json!({ "old": PASSWORD, "new": "another password" });
    let answer = server.web("POST", "/password", &cookie, body).await;
    assert_eq!(answer.status, 429);

    let server = Server::start("limited-enroll").await;
    let enroll = || server.agent("POST", "/enroll", "", enrollment("wrong"));
    for _ in 0..10 {
        assert_eq!(enroll().await.code(), "invite");
    }
    assert_eq!(enroll().await.status, 429);
}

#[tokio::test]
async fn a_new_password_ends_open_invites() {
    let server = Server::start("invites-end").await;
    let cookie = server.set_up().await;
    let code = server.invite(&cookie).await.code;
    let body = json!({ "old": PASSWORD, "new": "another password" });
    let answer = server.web("POST", "/password", &cookie, body).await;
    assert_eq!(answer.status, 204);
    let answer = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    assert_eq!(answer.code(), "invite");
    let code = server.invite(&cookie).await.code;
    server.app.admin.forget_password().await.unwrap();
    let answer = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    assert_eq!(answer.code(), "invite");
}

#[tokio::test]
async fn the_recovery_key_needs_the_password_again() {
    let server = Server::start("recovery").await;
    let cookie = server.set_up().await;
    let ask = |password: &str| {
        let body = json!({ "password": password });
        server.web("POST", "/recovery-key", &cookie, body)
    };
    assert_eq!(ask("wrong password").await.code(), "wrong_password");
    let key = ask(PASSWORD).await.body["key"].as_str().unwrap().to_owned();
    assert_eq!(key, *server.app.store.recovery_key());
    let saved = || async {
        let session = server.web("GET", "/session", &cookie, Value::Null).await;
        session.body["recovery_key_saved"].as_bool().unwrap()
    };
    assert!(!saved().await);
    for _ in 0..2 {
        let answer = server.web("POST", "/recovery-key/saved", &cookie, Value::Null);
        assert_eq!(answer.await.status, 204);
    }
    assert!(saved().await);
}

#[tokio::test]
async fn an_invite_connects_one_device_which_stays_until_it_is_removed() {
    let server = Server::start("devices").await;
    let cookie = server.set_up().await;
    let invite = server.invite(&cookie).await;
    assert_eq!(invite.address, format!("https://{}", server.address));
    assert_eq!(invite.fingerprint, Some(server.fingerprint));

    let mut nameless = enrollment(&invite.code);
    nameless["name"] = " ".into();
    let refused = server.agent("POST", "/enroll", "", nameless).await;
    assert_eq!(refused.code(), "name", "the invite is not used up by this");
    let enroll = || server.agent("POST", "/enroll", "", enrollment(&invite.code));
    let answer = enroll().await;
    assert_eq!(answer.status, 200);
    let token = answer.body["token"].as_str().unwrap().to_owned();
    assert_eq!(enroll().await.code(), "invite", "an invite works once");

    let devices = || server.web("GET", "/devices", &cookie, Value::Null);
    let device = devices().await.body[0].clone();
    assert_eq!(device["name"], "Laptop");
    assert_eq!(
        (&device["online"], &device["last_seen_at"]),
        (&json!(false), &Value::Null)
    );

    let poll = |token: &str, revision: i64| {
        let path = format!("/poll?revision={revision}&agent_version=0.2.0");
        let token = token.to_owned();
        let server = &server;
        async move { server.agent("GET", &path, &token, Value::Null).await }
    };
    let answer = poll(&token, -1).await;
    assert_eq!(answer.body["config"], json!({ "revision": 0, "jobs": [] }));
    let answer = poll(&token, 0).await;
    assert_eq!(answer.body, json!({ "config": null, "commands": [] }));
    let device = devices().await.body[0].clone();
    assert_eq!(
        (&device["online"], &device["agent_version"]),
        (&json!(true), &json!("0.2.0"))
    );

    let path = format!("/devices/{}", device["id"]);
    let rename = server.web("PATCH", &path, &cookie, json!({ "name": "Desk" }));
    assert_eq!(rename.await.status, 204);
    assert_eq!(devices().await.body[0]["name"], "Desk");
    // A device is no admin and the admin is no device.
    let as_cookie = format!("hangar_backup_session={token}");
    let answer = server.web("GET", "/devices", &as_cookie, Value::Null).await;
    assert_eq!(answer.status, 401);
    assert_eq!(
        poll(cookie.split_once('=').unwrap().1, 0).await.code(),
        "token"
    );

    let remove = || server.web("DELETE", &path, &cookie, Value::Null);
    assert_eq!(remove().await.status, 204);
    assert_eq!(remove().await.code(), "not_found");
    assert_eq!(poll(&token, 0).await.status, 401);
}

#[tokio::test]
async fn an_invite_expires_and_other_protocol_versions_are_told() {
    let server = Server::start("invites").await;
    let (code, expires_ms) = server.app.devices.invite(0).await.unwrap();
    assert_eq!(expires_ms, INVITE_LIFE_MS);
    let request = serde_json::from_value(enrollment(&code)).unwrap();
    let late = server.app.devices.enroll(&request, INVITE_LIFE_MS).await;
    assert!(late.is_err());
    let in_time = server
        .app
        .devices
        .enroll(&request, INVITE_LIFE_MS - 1)
        .await;
    assert!(in_time.is_ok());
    for header in ["", "hangar-backup-protocol: 2\r\n"] {
        let answer = server.raw("POST", "/agent/v1/enroll", header, "{}").await;
        assert_eq!((answer.status, answer.code()), (426, "protocol"));
    }
}

#[tokio::test]
async fn bad_bodies_are_refused_without_repeating_them() {
    let server = Server::start("bodies").await;
    let headers = "x-hangar-backup: 1\r\nContent-Type: application/json\r\n";
    for body in [
        r#"{"password":"geheim""#,
        r#"{"password":"x","geheim":1}"#,
        &format!(r#"{{"password":"geheim{}"}}"#, "x".repeat(70_000)),
    ] {
        let answer = server.raw("POST", "/api/v1/login", headers, body).await;
        assert_eq!(answer.code(), "bad_request");
        assert!((400..500).contains(&answer.status));
        assert!(!answer.body.to_string().contains("geheim"));
    }
    for path in ["/api/v1/nope", "/agent/v1/nope", "/assets/nope.js"] {
        let headers = "hangar-backup-protocol: 1\r\n";
        assert_eq!(
            server.raw("GET", path, headers, "").await.status,
            404,
            "{path}"
        );
    }
    let health = server.raw("GET", "/api/v1/health", "", "").await;
    assert_eq!(health.body["protocol_version"], 1);
}

#[tokio::test]
async fn certificate_sessions_and_devices_survive_a_restart_and_polls_do_not_hold_it_up() {
    let root = root("restart");
    let long = Duration::from_secs(60);
    let server = Server::start_in(&root, true, long).await;
    let cookie = server.set_up().await;
    let code = server.invite(&cookie).await.code;
    let answer = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    let token = answer.body["token"].as_str().unwrap().to_owned();
    let fingerprint = server.fingerprint;
    let poll = "/poll?revision=0&agent_version=1";
    let started = std::time::Instant::now();
    let held = async {
        let answer = server.agent("GET", poll, &token, Value::Null).await;
        assert_eq!(answer.status, 200);
    };
    let stop = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.app.stopping.send_replace(true);
    };
    tokio::join!(held, stop);
    server.stop().await;
    assert!(started.elapsed() < Duration::from_secs(8));

    let server = Server::start_in(&root, true, Duration::ZERO).await;
    assert_eq!(server.fingerprint, fingerprint);
    assert!(server.app.admin.setup_code().is_none());
    assert_eq!(server.session_state(&cookie).await, "signed_in");
    let answer = server.agent("GET", poll, &token, Value::Null).await;
    assert_eq!(answer.status, 200);

    server.app.admin.forget_password().await.unwrap();
    server.stop().await;
    let server = Server::start_in(&root, true, Duration::ZERO).await;
    assert_eq!(server.session_state(&cookie).await, "setup");
    let answer = server.agent("GET", poll, &token, Value::Null).await;
    assert_eq!(answer.status, 200, "devices stay");
    server.set_up().await;
}

#[tokio::test]
async fn a_client_accepts_no_other_certificate() {
    let server = Server::start("pin").await;
    let client = hangar_backup_tls::client_config(Fingerprint([7; 32])).unwrap();
    let stream = TcpStream::connect(server.address).await.unwrap();
    let connected = tokio_rustls::TlsConnector::from(Arc::new(client))
        .connect("localhost".try_into().unwrap(), stream)
        .await;
    assert!(connected.is_err());
}

/// Everybody can see the certificate. Without its key nobody is the server.
#[tokio::test]
async fn the_certificate_alone_does_not_make_a_server() {
    let make = || rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let (own, foreign) = (make(), make());
    let certificate = own.cert.der().clone();
    let fingerprint = hangar_backup_tls::fingerprint(&certificate);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    for (key, genuine) in [(&own.signing_key, true), (&foreign.signing_key, false)] {
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into();
        let key = provider.key_provider.load_private_key(key).unwrap();
        // Unlike `with_single_cert`, this does not notice that the key is another one.
        let shown = rustls::sign::CertifiedKey::new(vec![certificate.clone()], key);
        let config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(shown)));
        let (near, far) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(async move {
            let _ = tokio_rustls::TlsAcceptor::from(Arc::new(config))
                .accept(far)
                .await;
        });
        let client = hangar_backup_tls::client_config(fingerprint).unwrap();
        let connected = tokio_rustls::TlsConnector::from(Arc::new(client))
            .connect("localhost".try_into().unwrap(), near)
            .await;
        assert_eq!(connected.is_ok(), genuine);
        server.await.unwrap();
    }
}

#[tokio::test]
async fn a_public_address_goes_into_invites_and_makes_the_cookie_secure() {
    let url = "https://backup.example.org";
    let server = Server::start_with(&root("public"), false, Some(url), Duration::ZERO).await;
    let code = server.app.admin.setup_code().unwrap().to_string();
    let body = json!({ "setup_code": code, "password": PASSWORD });
    let answer = server.web("POST", "/setup", "", body).await;
    assert!(answer.header("set-cookie").unwrap().contains("; Secure"));
    let invite = server.invite(&answer.cookie()).await;
    assert_eq!((invite.address.as_str(), invite.fingerprint), (url, None));
}

#[tokio::test]
async fn an_unencrypted_address_gets_no_invite() {
    let server = Server::start_in(&root("no-address"), false, Duration::ZERO).await;
    let cookie = server.set_up().await;
    let headers = format!("x-hangar-backup: 1\r\nCookie: {cookie}\r\n");
    let request = format!(
        "POST /api/v1/enrollments HTTP/1.1\r\nHost: nas:8480\r\nConnection: close\r\n{headers}\r\n"
    );
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 409"), "{answer}");
}

#[tokio::test]
async fn behind_a_proxy_the_clients_address_counts() {
    let server = Server::start_in(&root("proxy"), false, Duration::ZERO).await;
    let code = server.app.admin.setup_code().unwrap().to_string();
    let body = json!({ "setup_code": code, "password": PASSWORD }).to_string();
    let headers = "x-hangar-backup: 1\r\nContent-Type: application/json\r\n";
    let answer = server.raw("POST", "/api/v1/setup", headers, &body).await;
    assert!(!answer.header("set-cookie").unwrap().contains("Secure"));
    let guess = |from: &str, password: &str| {
        let headers = format!("{headers}X-Forwarded-For: 6.6.6.6, {from}\r\n");
        let body = json!({ "password": password }).to_string();
        let server = &server;
        async move { server.raw("POST", "/api/v1/login", &headers, &body).await }
    };
    for _ in 0..10 {
        assert_eq!(guess("1.1.1.1", "wrong password").await.status, 403);
    }
    assert_eq!(guess("1.1.1.1", PASSWORD).await.status, 429);
    assert_eq!(guess("2.2.2.2", PASSWORD).await.status, 204);
}
