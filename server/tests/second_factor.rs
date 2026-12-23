//! Signing in with a second factor.

use aws_lc_rs::hmac;
use hangar_backup_server::admin::AdminError;
use hangar_backup_server::second_factor::FactorError;
use serde_json::{json, Value};

mod common;
use common::*;

/// What the app on the phone shows, worked out from the text the server gave it.
fn app_code(secret: &str, at_ms: i64) -> String {
    let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bits: String = secret
        .chars()
        .map(|letter| format!("{:05b}", letters.find(letter).unwrap()))
        .collect();
    let key: Vec<u8> = (0..bits.len() / 8)
        .map(|at| u8::from_str_radix(&bits[at * 8..at * 8 + 8], 2).unwrap())
        .collect();
    assert_eq!(key.len(), 20);
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
    let tag = hmac::sign(&key, &(at_ms / 30_000).to_be_bytes());
    let tag = tag.as_ref();
    let at = usize::from(tag[19] & 15);
    let number = u32::from_be_bytes(tag[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", number % 1_000_000)
}

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

async fn post(server: &Server, path: &str, cookie: &str, body: Value) -> Answer {
    server.web("POST", path, cookie, body).await
}

/// The secret and the recovery codes.
async fn turn_on(server: &Server, cookie: &str) -> (String, Vec<String>) {
    let begun = post(
        server,
        "/second-factor/begin",
        cookie,
        json!({ "password": PASSWORD }),
    );
    let secret = begun.await.body["secret"].as_str().unwrap().to_owned();
    // The step before, so the tests can still use the one of now.
    let code = json!({ "code": app_code(&secret, now_ms() - 30_000) });
    let confirmed = post(server, "/second-factor/confirm", cookie, code).await;
    assert_eq!(confirmed.status, 200);
    let codes = serde_json::from_value(confirmed.body["codes"].clone()).unwrap();
    (secret, codes)
}

#[tokio::test]
async fn the_password_alone_no_longer_signs_in() {
    let server = Server::start("factor").await;
    let cookie = server.set_up().await;
    let other = server.log_in(PASSWORD).await.cookie();
    let state = || server.web("GET", "/second-factor", &cookie, Value::Null);
    let off = json!({ "enabled": false, "recovery_codes_left": 0 });
    assert_eq!(state().await.body, off);

    let begin = |password: &str| {
        let body = json!({ "password": password });
        post(&server, "/second-factor/begin", &cookie, body)
    };
    assert_eq!(begin("wrong password").await.code(), "wrong_password");
    let early = post(
        &server,
        "/second-factor/confirm",
        &cookie,
        json!({ "code": "123456" }),
    );
    assert_eq!(early.await.code(), "not_begun");
    let begun = begin(PASSWORD).await.body;
    let secret = begun["secret"].as_str().unwrap();
    assert!(begun["uri"]
        .as_str()
        .unwrap()
        .starts_with("otpauth://totp/Hangar%20Backup:admin?secret="));
    assert_eq!(state().await.body, off, "not before a code was right");
    assert_eq!(server.log_in(PASSWORD).await.status, 204);
    let wrong = json!({ "code": app_code(secret, now_ms() + 3_600_000) });
    let refused = post(&server, "/second-factor/confirm", &cookie, wrong).await;
    assert_eq!((refused.status, refused.code()), (401, "code"));

    let (secret, codes) = turn_on(&server, &cookie).await;
    assert_eq!(codes.len(), 10);
    assert_eq!(
        state().await.body,
        json!({ "enabled": true, "recovery_codes_left": 10 })
    );
    assert_eq!(server.session_state(&cookie).await, "signed_in");
    assert_eq!(server.session_state(&other).await, "signed_out");
    assert_eq!(begin(PASSWORD).await.code(), "already_on");

    let needed = server.log_in(PASSWORD).await;
    assert_eq!((needed.status, needed.code()), (401, "code_needed"));
    assert!(
        needed.header("set-cookie").is_none(),
        "no cookie of a known browser"
    );
    assert_eq!(
        server.log_in("wrong password").await.code(),
        "wrong_password"
    );
    let log_in = |code: &str| {
        let body = json!({ "password": PASSWORD, "code": code });
        post(&server, "/login", "", body)
    };
    let code = app_code(&secret, now_ms());
    let spaced = format!("{} {}", &code[..3], &code[3..]);
    assert_eq!(log_in(&spaced).await.status, 204);
    let again = log_in(&code).await;
    assert_eq!(
        (again.status, again.code()),
        (401, "code"),
        "a code works once"
    );
    assert!(again.header("set-cookie").is_none());

    assert_eq!(log_in(&codes[3].to_lowercase()).await.status, 204);
    assert_eq!(log_in(&codes[3]).await.code(), "code");
    assert_eq!(state().await.body["recovery_codes_left"], 9);

    let disable = |body: Value| post(&server, "/second-factor/disable", &cookie, body);
    let without = disable(json!({ "password": PASSWORD })).await;
    assert_eq!(without.code(), "code_needed");
    let right = json!({ "password": PASSWORD, "code": codes[0] });
    assert_eq!(disable(right).await.status, 204);
    assert_eq!(state().await.body, off);
    assert_eq!(server.log_in(PASSWORD).await.status, 204);
}

#[tokio::test]
async fn the_right_password_buys_no_guesses_at_the_code() {
    let server = Server::start("factor-guess").await;
    let cookie = server.set_up().await;
    let (secret, codes) = turn_on(&server, &cookie).await;
    for round in 0..5 {
        assert_eq!(server.log_in(PASSWORD).await.status, 401, "{round}");
        let body = json!({ "password": PASSWORD, "code": "WRONG" });
        assert_eq!(post(&server, "/login", "", body).await.status, 401);
    }
    assert_eq!(server.log_in(PASSWORD).await.status, 429);
    let body = json!({ "password": PASSWORD, "code": codes[0] });
    assert_eq!(post(&server, "/login", "", body).await.status, 429);
    drop(secret);
}

/// Not with the routes of somebody who is signed in either.
#[tokio::test]
async fn no_route_with_the_password_alone_wipes_out_wrong_codes() {
    let server = Server::start("factor-routes").await;
    let cookie = server.set_up().await;
    turn_on(&server, &cookie).await;
    let mut checked = 0;
    for _ in 0..4 {
        for n in 0..4 {
            let body = json!({ "password": PASSWORD, "code": format!("00000{n}") });
            let answer = post(&server, "/second-factor/disable", &cookie, body).await;
            checked += u32::from(answer.status == 401);
        }
        let body = json!({ "password": PASSWORD });
        for path in ["/recovery-key", "/second-factor/begin"] {
            let answer = post(&server, path, &cookie, body.clone()).await;
            assert_ne!(answer.status, 200, "{path}");
        }
    }
    assert!(checked <= 10, "{checked} guesses");
}

#[tokio::test]
async fn the_key_and_a_new_password_take_a_code() {
    let server = Server::start("factor-key").await;
    let cookie = server.set_up().await;
    let ask = |path: &'static str, body: Value| post(&server, path, &cookie, body);
    let without = json!({ "password": PASSWORD });
    assert_eq!(ask("/recovery-key", without.clone()).await.status, 200);
    let (_, codes) = turn_on(&server, &cookie).await;
    let new = "another long password";
    let change = json!({ "old": PASSWORD, "new": new });
    for (path, body) in [("/recovery-key", &without), ("/password", &change)] {
        let needed = ask(path, body.clone()).await;
        assert_eq!(
            (needed.status, needed.code()),
            (401, "code_needed"),
            "{path}"
        );
        let mut body = body.clone();
        body["code"] = "WRONG".into();
        let wrong = ask(path, body).await;
        assert_eq!((wrong.status, wrong.code()), (401, "code"), "{path}");
    }
    let with = |mut body: Value, code: &str| {
        body["code"] = code.into();
        body
    };
    let key = ask("/recovery-key", with(without, &codes[0])).await;
    assert_eq!(key.status, 200);
    assert!(key.body["key"].is_string());
    // One that is too short costs no code.
    let short = json!({ "old": PASSWORD, "new": "short" });
    assert_eq!(ask("/password", with(short, &codes[1])).await.status, 422);
    assert_eq!(ask("/password", with(change, &codes[1])).await.status, 204);
    let body = json!({ "password": new, "code": codes[2] });
    assert_eq!(post(&server, "/login", "", body).await.status, 204);
}

/// Somebody who only knew the password may have made one.
#[tokio::test]
async fn turning_it_on_ends_open_invites() {
    let server = Server::start("factor-invites").await;
    let cookie = server.set_up().await;
    let invite = server.invite(&cookie).await;
    turn_on(&server, &cookie).await;
    let answer = server
        .agent("POST", "/enroll", "", enrollment(&invite.code))
        .await;
    assert_eq!(answer.code(), "invite");
}

#[tokio::test]
async fn one_code_signs_in_once_also_at_the_same_time() {
    let server = Server::start("factor-race").await;
    let cookie = server.set_up().await;
    let (secret, codes) = turn_on(&server, &cookie).await;
    let now = now_ms();
    for code in [&app_code(&secret, now), &codes[0]] {
        let admin = &server.app.admin;
        let log_in = || admin.log_in(PASSWORD.to_owned().into(), Some(code), now);
        let (one, two) = tokio::join!(log_in(), log_in());
        assert_ne!(one.is_ok(), two.is_ok());
        let refused = one.err().or(two.err());
        assert!(matches!(
            refused,
            Some(AdminError::Factor(FactorError::Code))
        ));
    }
}

#[tokio::test]
async fn whoever_has_the_server_gets_back_in_and_the_database_holds_no_code() {
    let server = Server::start("factor-reset").await;
    let cookie = server.set_up().await;
    let (secret, codes) = turn_on(&server, &cookie).await;
    server.app.admin.forget_password().await.unwrap();
    let left = server.app.admin.second_factor().await.unwrap();
    assert!(!left.enabled);
    assert_eq!(left.recovery_codes_left, 0);
    server.stop().await;
    let data = folder_of("factor-reset").join("data");
    let bytes = std::fs::read(data.join("hangar-backup.db")).unwrap();
    for text in codes.iter().chain([&secret]) {
        let found = bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes());
        assert!(!found);
    }
}
