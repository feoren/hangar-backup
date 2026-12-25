//! Sign-in and devices over real TLS connections, as a browser and an agent see them.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::Fingerprint;
use hangar_backup_server::admin::{MAX_SESSIONS, SESSION_IDLE_MS, SESSION_LIFE_MS};
use hangar_backup_server::devices::INVITE_LIFE_MS;
use hangar_backup_server::proxies::TrustedProxies;
use hangar_backup_server::serve::MAX_PER_ADDRESS;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::*;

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
    assert_eq!(server.log_in(PASSWORD).await.status, 200);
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
    assert_eq!(status, [200, 409]);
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
        for cookie in [
            "",
            "__Host-hangar_backup_session=",
            "__Host-hangar_backup_session=abc",
        ] {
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

/// Cookies do not tell ports apart. Over HTTPS the session's cookie has the `__Host-` prefix, so
/// no plain HTTP page and no other host under the same domain can set one the server would read.
#[tokio::test]
async fn over_https_only_the_host_cookie_holds_the_session() {
    let server = Server::start("host-cookie").await;
    let code = server.app.admin.setup_code().unwrap().to_string();
    let body = json!({ "setup_code": code, "password": PASSWORD });
    let answer = server.web("POST", "/setup", "", body).await;
    let lines: Vec<&str> = answer
        .head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, value)| value)
        .collect();
    let session = lines[0];
    assert!(
        session.starts_with("__Host-hangar_backup_session="),
        "{session}"
    );
    let attributes: Vec<&str> = session.split("; ").skip(1).collect();
    for part in ["Path=/", "Secure", "HttpOnly", "SameSite=Strict"] {
        assert!(attributes.contains(&part), "{session}");
    }
    assert!(
        !session.to_ascii_lowercase().contains("domain="),
        "{session}"
    );
    let browser = lines
        .iter()
        .find(|line| line.starts_with("__Secure-hangar_backup_browser="))
        .expect("the known browser's cookie");
    assert!(
        browser.split("; ").any(|part| part == "Secure"),
        "{browser}"
    );
    // The cookies of versions before the prefixes are taken away.
    for old in ["hangar_backup_session=;", "hangar_backup_browser=;"] {
        let line = lines.iter().find(|line| line.starts_with(old));
        let line = line.unwrap_or_else(|| panic!("{old} in {lines:?}"));
        assert!(line.contains("Max-Age=0"), "{line}");
    }

    let cookie = answer.cookie();
    assert_eq!(server.session_state(&cookie).await, "signed_in");
    // One of the same name that comes first does not hide the real one; a long list is not read.
    let planted = "__Host-hangar_backup_session=abc; ";
    let behind = |count: usize| format!("{}{cookie}", planted.repeat(count));
    assert_eq!(server.session_state(&behind(3)).await, "signed_in");
    assert_eq!(server.session_state(&behind(4)).await, "signed_out");
    // The same token without the prefix may have come from a page that was not encrypted.
    let plain = format!("hangar_backup_session={}", token_of(&cookie));
    let plain = with_secret(&plain, secret_of(&cookie));
    assert_eq!(server.session_state(&plain).await, "signed_out");
    let answer = server.web("GET", "/devices", &plain, Value::Null).await;
    assert_eq!((answer.status, answer.code()), (401, "signed_out"));
    let answer = server.web("POST", "/logout", &cookie, Value::Null).await;
    assert_eq!(answer.status, 204);
    let gone = answer.header("set-cookie").unwrap();
    assert!(gone.starts_with("__Host-hangar_backup_session=;"), "{gone}");
    assert!(gone.contains("Max-Age=0"), "{gone}");
    assert_eq!(server.session_state(&cookie).await, "signed_out");
}

#[tokio::test]
async fn a_session_ends_by_signing_out_and_by_time() {
    let server = Server::start("sessions").await;
    let cookie = server.set_up().await;
    let answer = server.web("POST", "/logout", &cookie, Value::Null).await;
    assert!(answer.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(server.session_state(&cookie).await, "signed_out");

    let admin = &server.app.admin;
    let sign_in = async || {
        let claim = admin.claim(None).await?;
        admin
            .log_in(claim, PASSWORD.to_owned().into(), None, 0)
            .await
    };
    let session =
        async |token: &str, secret: &str, now| admin.session_of_page(&[token], secret, now).await;
    assert!(session(token_of(&cookie), secret_of(&cookie), 0)
        .await
        .is_err());
    let idle = sign_in().await.unwrap();
    assert!(session(&idle.token, &idle.secret, 0).await.is_ok());
    assert!(session(&idle.token, &idle.secret, SESSION_IDLE_MS)
        .await
        .is_err());
    let used = sign_in().await.unwrap();
    let mut now = 0;
    while now + SESSION_IDLE_MS / 2 < SESSION_LIFE_MS {
        now += SESSION_IDLE_MS / 2;
        assert!(
            session(&used.token, &used.secret, now).await.is_ok(),
            "{now}"
        );
    }
    assert!(session(&used.token, &used.secret, SESSION_LIFE_MS)
        .await
        .is_err());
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
    assert_eq!(server.log_in(new).await.status, 200);
}

/// The tabs of a browser share its one cookie, and each has a secret of its own.
#[tokio::test]
async fn a_new_tab_signs_in_beside_the_others() {
    let server = Server::start("tabs").await;
    let first = server.set_up().await;
    let password = |word: &str| json!({ "password": word });
    let sign_in = async |cookie: &str| {
        let answer = server.web("POST", "/login", cookie, password(PASSWORD));
        answer.await.cookie()
    };
    let second = sign_in(cookie_alone(&first)).await;
    assert_eq!(token_of(&first), token_of(&second));
    assert_ne!(secret_of(&first), secret_of(&second));
    let states = async |first: &str, second: &str| {
        [
            server.session_state(first).await,
            server.session_state(second).await,
        ]
    };
    assert_eq!(states(&first, &second).await, ["signed_in", "signed_in"]);
    // A token that opens nothing, whoever set it, is not taken over.
    let planted = "__Host-hangar_backup_session=abc";
    let third = sign_in(planted).await;
    assert!(token_of(&third).len() == 64 && token_of(&third) != token_of(&first));
    // Neither is that of somebody else.
    let (_, anna) = server.member(&first, "Anna", &[]).await;
    let fourth = sign_in(cookie_alone(&anna)).await;
    assert_ne!(token_of(&fourth), token_of(&anna));

    // A new password ends every tab but the one it was set in.
    let new = "a whole new password";
    let body = json!({ "old": PASSWORD, "new": new });
    let changed = server.web("POST", "/password", &second, body).await;
    assert_eq!(changed.status, 204);
    assert_eq!(states(&first, &second).await, ["signed_out", "signed_in"]);
    // Signing out ends all of them: the cookie is gone.
    let again = server.web("POST", "/login", cookie_alone(&second), password(new));
    let again = again.await.cookie();
    assert_eq!(states(&again, &second).await, ["signed_in", "signed_in"]);
    let out = server.web("POST", "/logout", &again, Value::Null).await;
    assert_eq!(out.status, 204);
    assert_eq!(states(&again, &second).await, ["signed_out", "signed_out"]);
}

/// Somebody else signed in in another tab, or another service on the host replaced the cookie: the
/// tab is locked out, and signing out there must still end what the old cookie would open.
#[tokio::test]
async fn signing_out_needs_no_cookie_and_leaves_that_of_somebody_else() {
    let server = Server::start("logout-replaced").await;
    let admin = server.set_up().await;
    let tab = server.web(
        "POST",
        "/login",
        cookie_alone(&admin),
        json!({ "password": PASSWORD }),
    );
    let tab = tab.await.cookie();
    let elsewhere = server.log_in(PASSWORD).await.cookie();
    let (_, anna) = server.member(&admin, "Anna", &[]).await;

    let replaced = with_secret(cookie_alone(&anna), secret_of(&admin));
    assert_eq!(server.session_state(&replaced).await, "signed_out");
    // The header against other websites stays necessary.
    let headers = format!("x-hangar-backup-session: {}\r\n", secret_of(&admin));
    let answer = server.raw("POST", "/api/v1/logout", &headers, "").await;
    assert_eq!((answer.status, answer.code()), (403, "header"));
    assert_eq!(server.session_state(&admin).await, "signed_in");

    let out = server.web("POST", "/logout", &replaced, Value::Null).await;
    assert_eq!(out.status, 204, "{}", out.text);
    assert_eq!(out.header("set-cookie"), None);
    // Every tab with the old cookie is over, and nobody else is.
    for ended in [&admin, &tab] {
        assert_eq!(server.session_state(ended).await, "signed_out");
    }
    for other in [&elsewhere, &anna] {
        assert_eq!(server.session_state(other).await, "signed_in");
    }
    let again = server.web("POST", "/logout", &replaced, Value::Null).await;
    assert_eq!((again.status, again.code()), (401, "signed_out"));

    // Without any cookie, and with its own behind a planted one, which goes.
    let alone = with_secret("none=1", secret_of(&elsewhere));
    let out = server.web("POST", "/logout", &alone, Value::Null).await;
    assert_eq!((out.status, out.header("set-cookie")), (204, None));
    let planted = format!("__Host-hangar_backup_session=abc; {anna}");
    let out = server.web("POST", "/logout", &planted, Value::Null).await;
    assert!(out.header("set-cookie").unwrap().contains("Max-Age=0"));
}

/// Every sign-in without the cookie of the one before adds one, so they would only grow.
#[tokio::test]
async fn a_person_has_a_limited_number_of_sessions() {
    let server = Server::start("many-sessions").await;
    let cookie = server.set_up().await;
    let (_, anna) = server.member(&cookie, "Anna", &[]).await;
    let admin = &server.app.admin;
    let now = common::people::now_ms();
    let count = async |of: &str| -> i64 {
        let text = format!("SELECT COUNT(*) FROM sessions WHERE member_id {of}");
        let text = sqlx::AssertSqlSafe(text);
        let pool = server.app.store.pool();
        sqlx::query_scalar(text).fetch_one(&pool).await.unwrap()
    };
    let sign_in = async |at| {
        let claim = admin.claim(None).await.unwrap();
        let password = PASSWORD.to_owned().into();
        admin.log_in(claim, password, None, at).await.unwrap()
    };
    let is_open = async |session, at| admin.session(session, at).await.is_ok();
    // The one of the setup is the first.
    let mut opened = Vec::new();
    for at in 1..MAX_SESSIONS {
        opened.push(sign_in(now + at * 1000).await);
    }
    assert_eq!(count("IS NULL").await, MAX_SESSIONS);
    // Used again, the oldest are no longer the ones to go.
    let later = now + 60 * 60 * 1000;
    assert_eq!(server.session_state(&cookie).await, "signed_in");
    assert!(is_open(&opened[0], later).await);

    let new = sign_in(later + 1).await;
    assert_eq!(count("IS NULL").await, MAX_SESSIONS);
    assert_eq!(server.session_state(&cookie).await, "signed_out");
    assert!(is_open(&opened[0], later + 1).await && is_open(&new, later + 1).await);
    let new = sign_in(later + 2).await;
    assert!(!is_open(&opened[1], later + 2).await && is_open(&opened[2], later + 2).await);
    assert!(is_open(&new, later + 2).await);

    // With a clock that went back the new one is the one used longest ago, and stays all the same.
    let back = sign_in(now).await;
    assert_eq!(count("IS NULL").await, MAX_SESSIONS);
    assert!(is_open(&back, now).await);
    assert_eq!(count("IS NOT NULL").await, 1);
    assert_eq!(server.session_state(&anna).await, "signed_in");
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
    let limits = json!({
        "upload_kib_per_second": null, "wait_on_battery": false, "wait_on_metered": false
    });
    let config = json!({
        "revision": 0, "jobs": [], "limits": limits, "takes_reasons": true, "takes_pause": true,
        "takes_expected": true,
        "pause": null, "wake": false
    });
    assert_eq!(answer.body["config"], config);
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
    let as_cookie = format!("__Host-hangar_backup_session={token}");
    let answer = server.web("GET", "/devices", &as_cookie, Value::Null).await;
    assert_eq!(answer.status, 401);
    assert_eq!(poll(token_of(&cookie), 0).await.code(), "token");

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
        &format!(r#"{{"password":"geheim{}"}}"#, "x".repeat(300_000)),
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
    // Nobody learns the version without signing in.
    assert_eq!(health.body["version"], Value::Null);
    let session = |cookie: String| async move {
        let answer = server.web("GET", "/session", &cookie, Value::Null).await;
        answer.body["server_version"].is_string()
    };
    assert!(!session(String::new()).await);
}

#[tokio::test]
async fn every_answer_keeps_search_engines_and_other_sites_away() {
    let server = Server::start("protection").await;
    for path in [
        "/",
        "/robots.txt",
        "/nope.js",
        "/api/v1/health",
        "/api/v1/runs",
        "/agent/v1/poll",
    ] {
        let answer = server.raw("GET", path, "", "").await;
        let robots = answer.header("x-robots-tag").unwrap_or_default();
        assert!(robots.starts_with("noindex, nofollow"), "{path}");
        for (name, value) in [
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("cross-origin-resource-policy", "same-origin"),
        ] {
            assert_eq!(answer.header(name), Some(value), "{path}");
        }
        let policy = answer.header("content-security-policy").unwrap();
        assert!(policy.contains("default-src 'self'"), "{path}");
        let hsts = answer.header("strict-transport-security");
        assert_eq!(hsts, Some("max-age=31536000"), "{path}");
    }
}

/// Browsers keep to HTTPS once they have seen it, unless the server is reached without.
#[tokio::test]
async fn https_is_kept_to_when_the_server_or_its_proxy_has_it() {
    async fn hsts(server: &Server) -> Option<String> {
        let answer = server.raw("GET", "/api/v1/health", "", "").await;
        answer
            .header("strict-transport-security")
            .map(str::to_owned)
    }
    let plain = Server::start_in(&root("hsts-plain"), false, Duration::ZERO).await;
    assert_eq!(hsts(&plain).await, None);
    plain.stop().await;
    let url = Some("https://backup.example.org");
    let proxied = Server::start_with(&root("hsts-proxy"), false, url, Duration::ZERO).await;
    assert_eq!(hsts(&proxied).await.as_deref(), Some("max-age=31536000"));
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
    assert!(answer.cookie().starts_with("__Host-hangar_backup_session="));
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
    // A browser keeps no cookie with a prefix from a page that is not encrypted.
    assert!(answer.cookie().starts_with("hangar_backup_session="));
    assert_eq!(server.session_state(&answer.cookie()).await, "signed_in");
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
    assert_eq!(guess("2.2.2.2", PASSWORD).await.status, 200);
}

/// Somebody who reaches the port without going through the proxy names any address he likes.
#[tokio::test]
async fn only_a_trusted_proxy_names_the_clients_address() {
    let root = root("untrusted-proxy");
    let server = Server::start_fully(&root, false, None, Duration::ZERO, |app| {
        app.trusted_proxies = TrustedProxies::parse("203.0.113.0/24").unwrap();
    })
    .await;
    let code = server.app.admin.setup_code().unwrap().to_string();
    let body = json!({ "setup_code": code, "password": PASSWORD }).to_string();
    let headers = "x-hangar-backup: 1\r\nContent-Type: application/json\r\n";
    assert_eq!(
        server
            .raw("POST", "/api/v1/setup", headers, &body)
            .await
            .status,
        200
    );
    let guess = |from: &str, password: &str| {
        let headers = format!("{headers}X-Forwarded-For: {from}\r\n");
        let body = json!({ "password": password }).to_string();
        let server = &server;
        async move { server.raw("POST", "/api/v1/login", &headers, &body).await }
    };
    for round in 0..10 {
        let from = format!("1.1.1.{round}");
        assert_eq!(guess(&from, "wrong password").await.status, 403);
    }
    // Each guess came from 127.0.0.1, whatever the header said.
    assert_eq!(guess("2.2.2.2", PASSWORD).await.status, 429);
}

#[tokio::test]
async fn one_address_gets_so_many_connections_and_no_more() {
    let server = Server::start("crowd").await;
    let mut open = Vec::new();
    for _ in 0..MAX_PER_ADDRESS {
        open.push(TcpStream::connect(server.address).await.unwrap());
    }
    // Until the server has accepted them all.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut one_more = TcpStream::connect(server.address).await.unwrap();
    let mut byte = [0; 1];
    let closed = one_more.read(&mut byte);
    let closed = tokio::time::timeout(Duration::from_secs(5), closed).await;
    assert!(matches!(closed, Ok(Ok(0) | Err(_))), "still open");
    open.clear();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.session_state("").await, "setup");
}

#[tokio::test]
async fn a_client_that_takes_nothing_is_cut_off() {
    let server = Server::start_fully(&root("stalled"), false, None, Duration::ZERO, |app| {
        app.paces.patience = Duration::from_millis(500);
    })
    .await;
    let page = server.raw("GET", "/", "", "").await;
    assert_eq!(page.status, 200);
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    let script = std::fs::read_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/dist/assets"),
    )
    .unwrap()
    .map(|file| file.unwrap())
    .max_by_key(|file| file.metadata().unwrap().len())
    .unwrap();
    let name = script.file_name().into_string().unwrap();
    let size = script.metadata().unwrap().len();
    // Far more than the buffers on the way hold.
    let count = 64 * 1024 * 1024 / size;
    let request = format!("GET /assets/{name} HTTP/1.1\r\nHost: x\r\n\r\n");
    for _ in 0..count {
        stream.write_all(request.as_bytes()).await.unwrap();
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut received = 0;
    let mut buffer = vec![0; 1024 * 1024];
    while let Ok(Ok(read @ 1..)) =
        tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer)).await
    {
        received += read as u64;
    }
    assert!(received < count * size, "everything arrived after all");
}
