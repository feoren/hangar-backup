//! Signing in with a passkey, with keys made here: that it works for each person with their own, and
//! that nothing else gets in.

use std::time::Duration;

use hangar_backup_protocol::passkey::{MAX_PASSKEYS, PASSKEY_SECONDS};
use hangar_backup_server::admin::AdminError;
use hangar_backup_server::passkeys::PasskeyError;
use serde_json::{json, Value};

mod common;
use common::passkeys::*;
use common::people::{app_code, known_browser, now_ms, MEMBER_PASSWORD};
use common::*;

async fn start(test: &str) -> (Server, String) {
    let poll = Duration::from_millis(50);
    let server = Server::start_with(&root(test), true, Some(ORIGIN), poll).await;
    let admin = server.set_up().await;
    (server, admin)
}

async fn deeds(server: &Server, admin: &str, deed: &str) -> Vec<Value> {
    let all = server.get("/activity", admin).await.body;
    let all = all.as_array().unwrap().iter();
    all.filter(|entry| entry["deed"] == deed).cloned().collect()
}

/// Always the same answer, whatever was wrong. The count of the address is cleared, so a test can try
/// more often than anybody else.
async fn refuse(server: &Server, body: Value, why: &str) {
    let refused = server.post("/passkeys/login", "", body).await;
    assert_eq!(
        (refused.status, refused.text.as_str()),
        (
            403,
            r#"{"code":"passkey","message":"this passkey does not sign in here"}"#
        ),
        "{why}"
    );
    assert_eq!(refused.header("set-cookie"), None, "{why}");
    assert_eq!(server.log_in(PASSWORD).await.status, 200);
}

#[tokio::test]
async fn a_passkey_signs_in_whom_it_belongs_to() {
    let (server, admin) = start("passkeys").await;
    let (_, anna) = server.member(&admin, "Anna", &[]).await;
    let none = server.get("/passkeys", &admin).await.body;
    assert_eq!(none, json!({ "host": HOST, "keys": [] }));

    let begun = server.begin_passkey(&admin, PASSWORD).await.body;
    assert_eq!(begun["host"], HOST);
    assert_eq!(begun["user_name"], "admin");
    assert_eq!(begun["exclude"], json!([]));
    let (own, hers) = (Authenticator::new(b"one"), Authenticator::new(b"two"));
    let made = own.make(&begun["challenge"], "  Phone ", &Said::making());
    let saved = server.post("/passkeys", &admin, made).await;
    assert_eq!(saved.status, 200, "{}", saved.text);
    assert_eq!(saved.body["name"], "Phone");
    assert_eq!(saved.body["last_used_at"], Value::Null);
    server.add_passkey(&anna, MEMBER_PASSWORD, &hers).await;

    let again = server.begin_passkey(&admin, PASSWORD).await.body;
    assert_eq!(again["exclude"], json!([encode(b"one")]));
    assert_eq!(again["user_handle"], begun["user_handle"]);
    assert_ne!(again["challenge"], begun["challenge"]);
    let of_anna = server.begin_passkey(&anna, MEMBER_PASSWORD).await.body;
    assert_eq!(of_anna["user_name"], "Anna");
    assert_eq!(of_anna["exclude"], json!([encode(b"two")]));
    assert_ne!(of_anna["user_handle"], begun["user_handle"]);

    for (key, role, name) in [
        (&own, "admin", Value::Null),
        (&hers, "member", json!("Anna")),
    ] {
        let signed_in = server.passkey_login(key, &Said::using(0)).await;
        assert_eq!(signed_in.status, 200, "{}", signed_in.text);
        let who = server.get("/session", &signed_in.cookie()).await.body;
        assert_eq!((&who["role"], &who["name"]), (&json!(role), &name));
        let known = known_browser(&signed_in);
        assert!(!known.is_empty());
    }
    let listed = server.get("/passkeys", &anna).await.body;
    assert_eq!(listed["keys"].as_array().unwrap().len(), 1);
    assert!(listed["keys"][0]["last_used_at"].is_i64());
    let added = deeds(&server, &admin, "passkey_added").await;
    let whose: Vec<_> = added.iter().map(|one| one["member"].clone()).collect();
    assert_eq!(whose, [json!("Anna"), Value::Null]);
    server.stop().await;
}

#[tokio::test]
async fn a_passkey_is_made_only_with_password_and_code() {
    let (server, admin) = start("passkeys-begin").await;
    let refused = server.begin_passkey(&admin, "something else").await;
    assert_eq!(refused.code(), "wrong_password");
    let (secret, _) = server.turn_on(&admin, PASSWORD).await;
    let refused = server.begin_passkey(&admin, PASSWORD).await;
    assert_eq!(refused.code(), "code_needed");
    let body = json!({ "password": PASSWORD, "code": app_code(&secret, now_ms()) });
    let begun = server.post("/passkeys/begin", &admin, body).await;
    assert_eq!(begun.status, 200, "{}", begun.text);
    let own = Authenticator::new(b"one");
    let made = own.make(&begun.body["challenge"], "Key", &Said::making());
    assert_eq!(server.post("/passkeys", &admin, made).await.status, 200);

    // It stands for both.
    let signed_in = server.passkey_login(&own, &Said::using(1)).await;
    assert_eq!(signed_in.status, 200, "{}", signed_in.text);
    // But not where the password is asked for again.
    let cookie = signed_in.cookie();
    let refused = server.post("/recovery-key", &cookie, json!({})).await;
    assert_ne!(refused.status, 200);
    let refused = server.begin_passkey(&cookie, PASSWORD).await;
    assert_eq!(refused.code(), "code_needed");
    server.stop().await;
}

#[tokio::test]
async fn what_makes_a_passkey_counts_once_in_its_session_and_only_as_it_should_be() {
    let (server, admin) = start("passkeys-made").await;
    let key = Authenticator::new(b"one");
    let begin = async || {
        let begun = server.begin_passkey(&admin, PASSWORD).await;
        begun.body["challenge"].clone()
    };
    let save = |body: Value| server.post("/passkeys", &admin, body);

    let invented = json!(encode(&[7; 32]));
    let refused = save(key.make(&invented, "Key", &Said::making())).await;
    assert_eq!((refused.status, refused.code()), (409, "not_begun"));

    let good = Said::making();
    type Change = fn(&mut Said);
    let changes: [(&str, Change); 7] = [
        ("for signing in", |said| said.kind = "webauthn.get"),
        ("another page", |said| said.origin = "https://evil.test"),
        ("another host", |said| said.host = "evil.test"),
        ("inside another page", |said| said.cross = json!(true)),
        ("nobody there", |said| said.flags &= !0x01),
        ("nobody checked", |said| said.flags &= !0x04),
        ("no key in it", |said| said.flags &= !0x40),
    ];
    for (why, change) in changes {
        let mut said = good.clone();
        change(&mut said);
        let challenge = begin().await;
        let refused = save(key.make(&challenge, "Key", &said)).await;
        assert_eq!((refused.status, refused.code()), (403, "passkey"), "{why}");
        let late = save(key.make(&challenge, "Key", &good)).await;
        assert_eq!(late.code(), "not_begun", "used up: {why}");
    }
    begin().await;
    let refused = save(key.make(&invented, "Key", &good)).await;
    assert_eq!(refused.code(), "passkey", "not the challenge it was given");
    // One for signing in is none for making.
    begin().await;
    let refused = save(key.make(&server.passkey_challenge().await, "Key", &good)).await;
    assert_eq!(refused.code(), "passkey");

    for (field, value) in [
        ("credential", json!(encode(b"other"))),
        ("credential", json!("")),
        ("public_key", json!(encode(b"no key"))),
        ("algorithm", json!(-257)),
        ("algorithm", json!(-8)),
        ("algorithm", json!(0)),
        ("client_data", json!("!")),
        ("authenticator_data", json!("AAAA")),
    ] {
        let mut made = key.make(&begin().await, "Key", &good);
        made[field] = value;
        let refused = save(made).await;
        assert_eq!(refused.code(), "passkey", "{field}");
    }

    let challenge = begin().await;
    let long = "x".repeat(41);
    for name in ["", "   ", long.as_str(), "a\nb"] {
        let refused = save(key.make(&challenge, name, &good)).await;
        assert_eq!((refused.status, refused.code()), (422, "name"));
    }
    // A name can be corrected. In another session of the same person it is nothing.
    let made = key.make(&challenge, "Key", &good);
    let other = server.log_in(PASSWORD).await.cookie();
    let refused = server.post("/passkeys", &other, made.clone()).await;
    assert_eq!(refused.code(), "not_begun");
    assert_eq!(save(made).await.status, 200);

    let refused = save(key.make(&begin().await, "Twice", &good)).await;
    assert_eq!(refused.code(), "passkey", "one identifier, one passkey");
    let listed = server.get("/passkeys", &admin).await.body;
    assert_eq!(listed["keys"].as_array().unwrap().len(), 1);
    server.stop().await;
}

#[tokio::test]
async fn nothing_but_the_right_answer_signs_in() {
    let (server, admin) = start("passkeys-refused").await;
    let key = Authenticator::new(b"one");
    server.add_passkey(&admin, PASSWORD, &key).await;

    type Change = fn(&mut Said);
    let changes: [(&str, Change); 8] = [
        ("another kind of key", |said| said.flags |= 0x08),
        ("for making one", |said| said.kind = "webauthn.create"),
        ("another page", |said| said.origin = "https://evil.test"),
        ("another port", |said| {
            said.origin = "https://backup.test:8443"
        }),
        ("another host", |said| said.host = "evil.test"),
        ("inside another page", |said| said.cross = json!(true)),
        ("nobody there", |said| said.flags = 0x04),
        ("nobody checked", |said| said.flags = 0x01),
    ];
    for (why, change) in changes {
        let mut said = Said::using(1);
        change(&mut said);
        let challenge = server.passkey_challenge().await;
        refuse(&server, key.answer(&challenge, &said), why).await;
    }
    let good = Said::using(1);
    let own = json!(encode(&[7; 72]));
    refuse(&server, key.answer(&own, &good), "an invented challenge").await;
    let short = json!(encode(&[7; 32]));
    refuse(&server, key.answer(&short, &good), "a short challenge").await;
    // One for making a passkey is none for signing in.
    let begun = server.begin_passkey(&admin, PASSWORD).await.body;
    refuse(&server, key.answer(&begun["challenge"], &good), "to make").await;

    let stranger = Authenticator::new(b"nobody's");
    let challenge = server.passkey_challenge().await;
    refuse(&server, stranger.answer(&challenge, &good), "unknown").await;
    let thief = Authenticator::new(b"one");
    let challenge = server.passkey_challenge().await;
    refuse(&server, thief.answer(&challenge, &good), "another key").await;
    for field in [
        "credential",
        "client_data",
        "authenticator_data",
        "signature",
    ] {
        for bent in ["", "!", "AAAA", &"A".repeat(20_000)] {
            let mut body = key.answer(&server.passkey_challenge().await, &good);
            body[field] = json!(bent);
            refuse(&server, body, field).await;
        }
    }

    // The same answer twice, whether the first one was good or not.
    let body = key.answer(&server.passkey_challenge().await, &good);
    let first = server.post("/passkeys/login", "", body.clone()).await;
    assert_eq!(first.status, 200, "{}", first.text);
    refuse(&server, body, "a second time").await;
    let challenge = server.passkey_challenge().await;
    refuse(&server, thief.answer(&challenge, &good), "a bad signature").await;
    refuse(&server, key.answer(&challenge, &Said::using(2)), "used up").await;

    let entries = deeds(&server, &admin, "sign_in_failed").await;
    assert!(!entries.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn an_authenticator_that_counts_never_counts_back() {
    let (server, admin) = start("passkeys-counter").await;
    let key = Authenticator::new(b"one");
    server.add_passkey(&admin, PASSWORD, &key).await;
    for fine in [0, 0, 5, 6] {
        let signed_in = server.passkey_login(&key, &Said::using(fine)).await;
        assert_eq!(signed_in.status, 200, "{fine}");
    }
    for back in [6, 5, 0] {
        let body = key.answer(&server.passkey_challenge().await, &Said::using(back));
        refuse(&server, body, "counts back").await;
    }
    // Noted after the answer.
    let mut noted = Vec::new();
    for _ in 0..100 {
        noted = deeds(&server, &admin, "sign_in_failed").await;
        if !noted.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(noted.len(), 1);
    assert_eq!(noted[0]["role"], "admin");
    let good = server.passkey_login(&key, &Said::using(u32::MAX)).await;
    assert_eq!(good.status, 200);
    server.stop().await;
}

#[tokio::test]
async fn a_challenge_counts_for_five_minutes() {
    let (server, admin) = start("passkeys-time").await;
    let key = Authenticator::new(b"one");
    let passkeys = &server.app.passkeys;
    let now = now_ms();
    let session = server
        .app
        .admin
        .session_of_page(&[token_of(&admin)], secret_of(&admin), now)
        .await
        .unwrap();
    for (later, fine) in [
        (PASSKEY_SECONDS * 1000 + 60_000, false),
        (-60_000, false),
        (PASSKEY_SECONDS * 1000 - 60_000, true),
    ] {
        let begun = server.begin_passkey(&admin, PASSWORD).await.body;
        let made = key.make(&begun["challenge"], "Key", &Said::making());
        let made = serde_json::from_value(made).unwrap();
        let saved = passkeys.save(session, &made, now + later).await;
        assert_eq!(saved.is_ok(), fine, "{later}");
        if let Err(error) = saved {
            assert!(matches!(error, PasskeyError::NotBegun));
        }
    }

    for (later, fine) in [
        (PASSKEY_SECONDS * 1000, false),
        (-1, false),
        (PASSKEY_SECONDS * 1000 - 1, true),
    ] {
        let asked = passkeys.challenge(now).unwrap();
        let login = key.answer(&json!(asked.challenge), &Said::using(0));
        let login = serde_json::from_value(login).unwrap();
        let known = passkeys.known(&login).await.unwrap();
        let done = passkeys.log_in(&login, known, &[], now + later).await;
        assert_eq!(done.is_ok(), fine, "{later}");
        if let Err(error) = done {
            assert!(matches!(error, AdminError::Passkey));
        }
    }

    // One of an earlier start of the server.
    let before = server.passkey_challenge().await;
    server.stop().await;
    let poll = Duration::from_millis(50);
    let folder = folder_of("passkeys-time");
    let server = Server::start_with(&folder, true, Some(ORIGIN), poll).await;
    refuse(&server, key.answer(&before, &Said::using(0)), "restarted").await;
    let signed_in = server.passkey_login(&key, &Said::using(0)).await;
    assert_eq!(signed_in.status, 200, "the passkey itself stays");
    server.stop().await;
}

#[tokio::test]
async fn a_new_password_an_invite_or_a_removal_takes_the_passkeys_along() {
    let (server, admin) = start("passkeys-gone").await;
    let (anna_id, anna) = server.member(&admin, "Anna", &[]).await;
    let (own, hers) = (Authenticator::new(b"one"), Authenticator::new(b"two"));
    let removed = server.add_passkey(&admin, PASSWORD, &own).await;
    let of_anna = server.add_passkey(&anna, MEMBER_PASSWORD, &hers).await;
    let count = async || {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM passkeys")
            .fetch_one(&server.app.store.pool())
            .await
            .unwrap()
    };

    for (id, cookie) in [(of_anna, &admin), (removed, &anna), (9999, &admin)] {
        let path = format!("/passkeys/{id}");
        let refused = server.web("DELETE", &path, cookie, Value::Null).await;
        assert_eq!((refused.status, refused.code()), (404, "not_found"));
    }
    let path = format!("/passkeys/{removed}");
    let gone = server.web("DELETE", &path, &admin, Value::Null).await;
    assert_eq!(gone.status, 204);
    assert_eq!(deeds(&server, &admin, "passkey_removed").await.len(), 1);
    let body = own.answer(&server.passkey_challenge().await, &Said::using(1));
    refuse(&server, body, "removed").await;

    // Locked: the passkey stays and does not help.
    let lock = |locked: bool| {
        let body = json!({ "locked": locked, "password": PASSWORD });
        let path = format!("/members/{anna_id}/locked");
        let (server, admin) = (&server, &admin);
        async move { server.web("PUT", &path, admin, body).await.status }
    };
    assert_eq!(lock(true).await, 204);
    let body = hers.answer(&server.passkey_challenge().await, &Said::using(1));
    refuse(&server, body, "locked").await;
    assert_eq!(count().await, 1);
    assert_eq!(lock(false).await, 204);
    let signed_in = server.passkey_login(&hers, &Said::using(2)).await;
    assert_eq!(signed_in.status, 200);

    // What was begun with the old password makes none.
    let anna = signed_in.cookie();
    let begun = server.begin_passkey(&anna, MEMBER_PASSWORD).await.body;
    let change = json!({ "old": MEMBER_PASSWORD, "new": "another one of hers" });
    let changed = server.post("/password", &anna, change).await;
    assert_eq!(changed.status, 204, "{}", changed.text);
    assert_eq!(count().await, 0, "a new password");
    let late = Authenticator::new(b"late").make(&begun["challenge"], "Key", &Said::making());
    let refused = server.post("/passkeys", &anna, late).await;
    assert_eq!(refused.code(), "wrong_password");
    assert_eq!(count().await, 0);

    server
        .add_passkey(&anna, "another one of hers", &hers)
        .await;
    let invite = format!("/members/{anna_id}/invite");
    let proof = json!({ "password": PASSWORD });
    let invited = server.post(&invite, &admin, proof).await;
    assert_eq!(invited.status, 200, "{}", invited.text);
    assert_eq!(count().await, 0, "an invite");
    let code = invited.body["code"].as_str().unwrap();
    let anna = server.join(code, MEMBER_PASSWORD).await.cookie();
    server.add_passkey(&anna, MEMBER_PASSWORD, &hers).await;
    let proof = json!({ "password": PASSWORD });
    let path = format!("/members/{anna_id}");
    let removed = server.web("DELETE", &path, &admin, proof).await;
    assert_eq!(removed.status, 204, "{}", removed.text);
    assert_eq!(count().await, 0, "removed");

    server.add_passkey(&admin, PASSWORD, &own).await;
    server.app.admin.forget_password().await.unwrap();
    assert_eq!(count().await, 0, "reset-password");
    server.stop().await;
}

#[tokio::test]
async fn ten_passkeys_are_enough() {
    let (server, admin) = start("passkeys-many").await;
    for index in 0..MAX_PASSKEYS - 1 {
        let key = Authenticator::new(format!("key {index}").as_bytes());
        server.add_passkey(&admin, PASSWORD, &key).await;
    }
    // Two sessions that both begin the last one.
    let other = server.log_in(PASSWORD).await.cookie();
    let first = server.begin_passkey(&admin, PASSWORD).await.body;
    let second = server.begin_passkey(&other, PASSWORD).await.body;
    let make = |id: &[u8], begun: &Value| {
        Authenticator::new(id).make(&begun["challenge"], "Key", &Said::making())
    };
    let saved = server.post("/passkeys", &admin, make(b"a", &first)).await;
    assert_eq!(saved.status, 200);
    let refused = server.post("/passkeys", &other, make(b"b", &second)).await;
    assert_eq!((refused.status, refused.code()), (409, "too_many_passkeys"));
    let refused = server.begin_passkey(&admin, PASSWORD).await;
    assert_eq!(refused.code(), "too_many_passkeys");
    let added = deeds(&server, &admin, "passkey_added").await;
    assert_eq!(added.len(), MAX_PASSKEYS, "each has an entry of its own");
    server.stop().await;
}

#[tokio::test]
async fn guessing_ends_and_keeps_the_known_browser_in() {
    let (server, admin) = start("passkeys-brake").await;
    let key = Authenticator::new(b"one");
    server.add_passkey(&admin, PASSWORD, &key).await;
    let known = known_browser(&server.passkey_login(&key, &Said::using(1)).await);
    let stranger = Authenticator::new(b"nobody's");
    for _ in 0..10 {
        let refused = server.passkey_login(&stranger, &Said::using(1)).await;
        assert_eq!(refused.code(), "passkey");
    }
    let blocked = server.passkey_login(&key, &Said::using(2)).await;
    assert_eq!((blocked.status, blocked.code()), (429, "too_many_attempts"));
    assert!(blocked.header("retry-after").is_some());
    assert_eq!(server.log_in(PASSWORD).await.code(), "too_many_attempts");
    let body = key.answer(&server.passkey_challenge().await, &Said::using(3));
    let own = server.post("/passkeys/login", &known, body).await;
    assert_eq!(own.status, 200, "{}", own.text);
    server.stop().await;
}

/// The name in the request is whatever the client writes.
#[tokio::test]
async fn without_an_address_with_a_name_there_are_no_passkeys() {
    for (test, address) in [
        ("passkeys-no-address", None),
        ("passkeys-ip", Some("https://192.168.1.4:8480")),
    ] {
        let poll = Duration::from_millis(50);
        let server = Server::start_with(&root(test), true, address, poll).await;
        let admin = server.set_up().await;
        let listed = server.get("/passkeys", &admin).await.body;
        assert_eq!(listed, json!({ "host": null, "keys": [] }));
        let begun = server.begin_passkey(&admin, PASSWORD).await;
        assert_eq!((begun.status, begun.code()), (409, "address"));
        let asked = server.post("/passkeys/challenge", "", json!({})).await;
        assert_eq!((asked.status, asked.code()), (409, "address"));
        let key = Authenticator::new(b"one");
        let body = key.answer(&json!(encode(&[7; 72])), &Said::using(1));
        let refused = server.post("/passkeys/login", "", body).await;
        assert_eq!((refused.status, refused.code()), (409, "address"));
        server.stop().await;
    }
}

/// Whoever knew the password alone could have made one, which would get around the code.
#[tokio::test]
async fn turning_the_second_factor_on_ends_the_passkeys_of_that_person() {
    let (server, admin) = start("passkeys-factor").await;
    let (_, anna) = server.member(&admin, "Anna", &[]).await;
    let intruder = server.log_in(PASSWORD).await.cookie();
    let (theirs, hers) = (Authenticator::new(b"intruder"), Authenticator::new(b"hers"));
    server.add_passkey(&intruder, PASSWORD, &theirs).await;
    server.add_passkey(&anna, MEMBER_PASSWORD, &hers).await;
    let signed_in = server.passkey_login(&theirs, &Said::using(1)).await;
    assert_eq!(signed_in.status, 200);
    // One that is only begun does not get through either.
    let begun = server.begin_passkey(&admin, PASSWORD).await.body;

    let (secret, _) = server.turn_on(&admin, PASSWORD).await;
    let left = server.get("/passkeys", &admin).await.body;
    assert_eq!(left["keys"], json!([]));
    let challenge = server.passkey_challenge().await;
    let body = theirs.answer(&challenge, &Said::using(2));
    let refused = server.post("/passkeys/login", "", body).await;
    assert_eq!((refused.status, refused.code()), (403, "passkey"));
    let gone = server.get("/passkeys", &signed_in.cookie()).await;
    assert_eq!(gone.status, 401);
    let late = Authenticator::new(b"late");
    let made = late.make(&begun["challenge"], "Key", &Said::making());
    assert_ne!(server.post("/passkeys", &admin, made).await.status, 200);
    // Those of others stay.
    let hers = server.passkey_login(&hers, &Said::using(1)).await;
    assert_eq!(hers.status, 200, "{}", hers.text);

    // A new one, made with the code, gets in.
    let body = json!({ "password": PASSWORD, "code": app_code(&secret, now_ms()) });
    let begun = server.post("/passkeys/begin", &admin, body).await;
    let own = Authenticator::new(b"own");
    let made = own.make(&begun.body["challenge"], "Key", &Said::making());
    assert_eq!(server.post("/passkeys", &admin, made).await.status, 200);
    let signed_in = server.passkey_login(&own, &Said::using(1)).await;
    assert_eq!(signed_in.status, 200, "{}", signed_in.text);
    server.stop().await;
}
