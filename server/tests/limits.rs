//! Limits that must not turn against the admin or the other devices: a slow device loses its place
//! for large pages, and whoever guesses passwords from the admin's address does not keep the
//! admin's browser out.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

mod common;
use common::*;

async fn connect(server: &Server) -> TlsStream<TcpStream> {
    let stream = TcpStream::connect(server.address).await.unwrap();
    let client = hangar_backup_tls::client_config(server.fingerprint).unwrap();
    let name = "localhost".try_into().unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(client))
        .connect(name, stream)
        .await
        .unwrap()
}

/// A device with a running run: its token and the run.
async fn device_with_run(server: &Server, cookie: &str) -> (String, i64) {
    let code = server.invite(cookie).await.code;
    let device = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    let token = device.body["token"].as_str().unwrap().to_owned();
    let settings = json!({
        "name": "Documents", "enabled": true, "paths": ["/home/me"], "excludes": [],
        "schedules": [], "retention": { "keep_last": null, "keep_days": null }
    });
    let path = format!("/devices/{}/jobs", device.body["device_id"]);
    let job = server.web("POST", &path, cookie, settings).await.body["id"].clone();
    let start = json!({ "job_id": job, "kind": "full", "trigger": "manual" });
    let run = server.agent("POST", "/runs", &token, start).await;
    (token, run.body["run_id"].as_i64().unwrap())
}

/// Above the size that needs the one place for large bodies.
const LARGE: usize = 9 * 1024 * 1024;

#[tokio::test]
async fn a_slow_device_loses_the_place_for_large_pages_to_others() {
    let server = Server::start_changed("slow-large", |app| {
        app.paces.patience = Duration::from_secs(1);
    })
    .await;
    let cookie = server.set_up().await;
    let (slow_token, slow_run) = device_with_run(&server, &cookie).await;
    let (token, run) = device_with_run(&server, &cookie).await;

    // A page far above the usual size, sent at a thousand bytes a second.
    let mut slow = connect(&server).await;
    let head = format!(
        "POST /agent/v1/runs/{slow_run}/entries HTTP/1.1\r\nHost: x\r\n\
         hangar-backup-protocol: 1\r\nAuthorization: Bearer {slow_token}\r\n\
         Content-Length: {LARGE}\r\n\r\n"
    );
    slow.write_all(head.as_bytes()).await.unwrap();
    slow.write_all(&[b' '; 1024]).await.unwrap();
    slow.flush().await.unwrap();
    let trickling = tokio::spawn(async move {
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(20) {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let sent = async {
                slow.write_all(&[b' '; 100]).await?;
                slow.flush().await
            };
            if sent.await.is_err() {
                break;
            }
        }
        let mut answer = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), slow.read_to_end(&mut answer)).await;
        String::from_utf8_lossy(&answer).into_owned()
    });
    // Until the slow one holds the place.
    tokio::time::sleep(Duration::from_millis(300)).await;

    let begin = Instant::now();
    let headers = format!("hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n");
    let path = format!("/agent/v1/runs/{run}/entries");
    let page = " ".repeat(LARGE);
    let answer = tokio::time::timeout(
        Duration::from_secs(30),
        server.raw("POST", &path, &headers, &page),
    )
    .await
    .expect("the slow device kept the place");
    // Read whole: it is no page, but it was taken in.
    assert_eq!((answer.status, answer.code()), (422, "bad_request"));
    assert!(
        begin.elapsed() < Duration::from_secs(15),
        "{:?}",
        begin.elapsed()
    );
    let cut_off = trickling.await.unwrap();
    assert!(
        cut_off.is_empty() || cut_off.starts_with("HTTP/1.1 408"),
        "{cut_off}"
    );
    server.stop().await;
}

/// One device keeps the place for large bodies as long as it can with one after the other. It still
/// has only one of them in the queue, so another device is next.
#[tokio::test]
async fn a_device_with_many_large_pages_does_not_keep_the_others_waiting() {
    let server = Server::start_changed("many-large", |app| {
        app.paces.patience = Duration::from_secs(3);
    })
    .await;
    let cookie = server.set_up().await;
    let (greedy_token, greedy_run) = device_with_run(&server, &cookie).await;
    let (token, run) = device_with_run(&server, &cookie).await;
    let mut greedy = Vec::new();
    for _ in 0..6 {
        let mut stream = connect(&server).await;
        let head = format!(
            "POST /agent/v1/runs/{greedy_run}/entries HTTP/1.1\r\nHost: x\r\n\
             hangar-backup-protocol: 1\r\nAuthorization: Bearer {greedy_token}\r\n\
             Content-Length: {LARGE}\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        // Nothing more comes, so each keeps the place for as long as the server is patient.
        greedy.push(stream);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    let begin = Instant::now();
    let headers = format!("hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n");
    let path = format!("/agent/v1/runs/{run}/entries");
    let page = " ".repeat(LARGE);
    // Small ones do not even wait for that.
    let small = server.raw("POST", &path, &headers, "[]").await;
    assert_eq!(small.status, 422);
    assert!(begin.elapsed() < Duration::from_secs(2));
    let answer = server.raw("POST", &path, &headers, &page).await;
    assert_eq!((answer.status, answer.code()), (422, "bad_request"));
    // After one of them, not after all six.
    let waited = begin.elapsed();
    assert!(waited < Duration::from_secs(8), "{waited:?}");
    drop(greedy);
    server.stop().await;
}

/// The value of the cookie of a known browser in an answer, as the browser sends it back.
fn browser_cookie(answer: &Answer) -> String {
    let line = answer
        .head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, value)| value)
        .find(|value| value.starts_with("__Secure-hangar_backup_browser="))
        .expect("a cookie of the browser");
    for part in ["Path=/api/v1", "HttpOnly", "SameSite=Strict", "Secure"] {
        assert!(
            line.split("; ").any(|attribute| attribute == part),
            "{line}"
        );
    }
    line.split(';').next().unwrap().to_owned()
}

async fn log_in_from(server: &Server, cookie: &str, password: &str) -> Answer {
    server
        .web("POST", "/login", cookie, json!({ "password": password }))
        .await
}

/// Behind Docker Desktop the admin and whoever guesses share one address.
#[tokio::test]
async fn whoever_guesses_from_the_same_address_does_not_keep_a_known_browser_out() {
    let server = Server::start("known-browser").await;
    let code = server.app.admin.setup_code().unwrap();
    let body = json!({ "setup_code": code.to_string(), "password": PASSWORD });
    let set_up = server.web("POST", "/setup", "", body).await;
    assert_eq!(set_up.status, 200);
    let first = browser_cookie(&set_up);
    let signed_in = log_in_from(&server, "", PASSWORD).await;
    let second = browser_cookie(&signed_in);
    assert_ne!(first, second);

    for _ in 0..10 {
        let guess = log_in_from(&server, "", "wrong password").await;
        assert_eq!(guess.status, 403);
    }
    assert_eq!(log_in_from(&server, "", PASSWORD).await.status, 429);
    let mut forged = second.clone();
    forged.pop();
    forged.push('x');
    assert_eq!(log_in_from(&server, &forged, PASSWORD).await.status, 429);

    // A cookie of the same name that another site set with a longer path comes first; it must not
    // hide the real one.
    let planted = format!("__Secure-hangar_backup_browser=00.00; {forged}; {first}");
    assert_eq!(log_in_from(&server, &planted, PASSWORD).await.status, 200);
    // Before the first sign-in after the update the browser has only the cookie without prefix.
    let earlier = first.strip_prefix("__Secure-").unwrap();
    assert_eq!(log_in_from(&server, earlier, PASSWORD).await.status, 200);
    let forged_earlier = forged.strip_prefix("__Secure-").unwrap();
    let guess = log_in_from(&server, forged_earlier, PASSWORD).await;
    assert_eq!(guess.status, 429);
    let admin = log_in_from(&server, &first, PASSWORD).await;
    assert_eq!(admin.status, 200);
    let session = admin.cookie();
    assert!(session.starts_with("__Host-hangar_backup_session="));
    assert_eq!(server.session_state(&session).await, "signed_in");
    // The right password from the browser clears neither the address nor anybody else.
    assert_eq!(log_in_from(&server, "", PASSWORD).await.status, 429);

    // A browser that guesses blocks only itself.
    for _ in 0..10 {
        let guess = log_in_from(&server, &second, "wrong password").await;
        assert_eq!(guess.status, 403);
    }
    assert_eq!(log_in_from(&server, &second, PASSWORD).await.status, 429);
    assert_eq!(log_in_from(&server, &first, PASSWORD).await.status, 200);

    // A new password makes every earlier cookie worthless; the browser that set it gets a new one.
    let body = json!({ "old": PASSWORD, "new": "another password" });
    let cookies = format!("{first}; {session}");
    let changed = server.web("POST", "/password", &cookies, body).await;
    assert_eq!(changed.status, 204);
    let renewed = browser_cookie(&changed);
    assert_eq!(
        log_in_from(&server, &first, "another password")
            .await
            .status,
        429
    );
    let renewed_in = log_in_from(&server, &renewed, "another password").await;
    assert_eq!(renewed_in.status, 200);
    server.stop().await;
}
