//! Members: the way in, the end of a session, and what the admin reads about it.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hangar_backup_protocol::people::{Deed, ACTIVITY_DAYS};
use hangar_backup_server::admin::{AdminError, SignedIn};
use hangar_backup_server::confirmed::Asked;
use hangar_backup_server::person::Person;
use hangar_backup_server::store::KEY_FILE;
use serde_json::{json, Value};
use tokio::task::JoinSet;

mod common;
use common::backups::{add_job, connect, DATABASE};
use common::people::{app_code, known_browser, now_ms, MEMBER_PASSWORD};
use common::*;

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

async fn sessions_of(server: &Server, member: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE member_id = ?")
        .bind(member)
        .fetch_one(&server.app.store.pool())
        .await
        .unwrap()
}

/// Past HTTP, where the limit on guessing would end the test early.
async fn log_in_past_limits(
    server: &Server,
    name: Option<&str>,
    password: &str,
) -> Result<SignedIn, AdminError> {
    let admin = &server.app.admin;
    let claim = admin.claim(name).await?;
    let password = password.to_owned().into();
    admin.log_in(claim, password, None, now_ms()).await
}

async fn is_over(server: &Server, session: &SignedIn) -> bool {
    let found = server.app.admin.session(session, now_ms()).await;
    found.is_err()
}

async fn deeds(server: &Server, admin: &str) -> Vec<Value> {
    let answer = server.get("/activity", admin).await;
    assert_eq!(answer.status, 200);
    answer.body.as_array().unwrap().clone()
}

#[tokio::test]
async fn an_invite_lets_a_member_in_once() {
    let server = Server::start("join").await;
    let admin = server.set_up().await;
    let session = server.get("/session", "").await.body;
    assert_eq!(session["has_members"], false);

    let (id, code) = server.add_member(&admin, " Anna ", &[]).await;
    let listed = server.get("/members", &admin).await.body;
    assert_eq!(listed[0]["name"], "Anna");
    assert_eq!(listed[0]["state"], "invited");
    assert!(listed[0]["invited_until"].as_i64().unwrap() > now_ms() / 1000 + 23 * 3600);
    assert_eq!(server.get("/session", "").await.body["has_members"], true);

    let wrong = server.join("no such code", MEMBER_PASSWORD).await;
    assert_eq!((wrong.status, wrong.code()), (403, "invite"));
    let short = server.join(&code, "short").await;
    assert_eq!((short.status, short.code()), (422, "password_length"));
    let joined = server.join(&code, MEMBER_PASSWORD).await;
    assert_eq!(joined.status, 200);
    known_browser(&joined);
    let again = server.join(&code, MEMBER_PASSWORD).await;
    assert_eq!((again.status, again.code()), (403, "invite"));

    let anna = joined.cookie();
    let session = server.get("/session", &anna).await.body;
    assert_eq!(session["state"], "signed_in");
    assert_eq!(
        (&session["role"], &session["name"]),
        (&json!("member"), &json!("Anna"))
    );
    assert_eq!(session["recovery_key_saved"], false);
    let session = server.get("/session", &admin).await.body;
    assert_eq!(
        (&session["role"], &session["name"]),
        (&json!("admin"), &Value::Null)
    );

    assert_eq!(server.sign_in(" ANNA ", MEMBER_PASSWORD).await.status, 200);
    for (name, password) in [
        ("Anna", PASSWORD),
        ("admin", MEMBER_PASSWORD),
        ("", MEMBER_PASSWORD),
    ] {
        let answer = server.sign_in(name, password).await;
        assert_eq!(
            (answer.status, answer.code()),
            (403, "wrong_password"),
            "{name}"
        );
    }
    for name in ["", "admin", " Admin "] {
        assert_eq!(server.sign_in(name, PASSWORD).await.status, 200, "{name}");
    }
    let listed = server.get("/members", &admin).await.body;
    assert_eq!(
        (&listed[0]["id"], &listed[0]["state"]),
        (&json!(id), &json!("active"))
    );
    assert_eq!(listed[0]["invited_until"], Value::Null);
    assert!(listed[0]["last_seen_at"].is_i64());
    server.stop().await;
}

#[tokio::test]
async fn an_invite_ends_after_its_time_and_with_a_new_one() {
    let server = Server::start("invite-ends").await;
    let admin = server.set_up().await;
    let (id, first) = server.add_member(&admin, "Anna", &[]).await;
    let invite = format!("/members/{id}/invite");
    let second = server
        .post(&invite, &admin, json!({ "password": PASSWORD }))
        .await
        .body["code"]
        .clone();
    let second = second.as_str().unwrap();
    assert_eq!(server.join(&first, MEMBER_PASSWORD).await.code(), "invite");

    let expires: i64 = sqlx::query_scalar("SELECT invite_expires_ms FROM members")
        .fetch_one(&server.app.store.pool())
        .await
        .unwrap();
    let join = |now| {
        let password = MEMBER_PASSWORD.to_owned().into();
        server.app.admin.join(second, password, now)
    };
    assert!(matches!(join(expires).await, Err(AdminError::Invite)));
    assert!(join(expires - 1).await.is_ok());
    // Only the hash of a code is kept.
    let hash: Option<Vec<u8>> = sqlx::query_scalar("SELECT invite_hash FROM members")
        .fetch_one(&server.app.store.pool())
        .await
        .unwrap();
    assert_eq!(hash, None);
    server.stop().await;
}

/// Neither the answer nor the time tells whether somebody has the name.
#[tokio::test]
async fn nobody_learns_which_names_there_are() {
    let server = Server::start("names").await;
    let admin = server.set_up().await;
    server.member(&admin, "Active", &[]).await;
    server.add_member(&admin, "Invited", &[]).await;
    let (locked, _) = server.member(&admin, "Locked", &[]).await;
    let lock = json!({ "locked": true });
    let path = format!("/members/{locked}/locked");
    assert_eq!(server.web("PUT", &path, &admin, lock).await.status, 204);

    let wrong = server.sign_in("Active", "wrong password").await;
    assert_eq!((wrong.status, wrong.code()), (403, "wrong_password"));
    for name in ["Nobody", "Invited", "Locked"] {
        let answer = server.sign_in(name, MEMBER_PASSWORD).await;
        assert_eq!(answer.status, wrong.status, "{name}");
        assert_eq!(answer.text, wrong.text, "{name}");
        assert_eq!(answer.header("set-cookie"), None, "{name}");
    }

    let fastest = async |name: &'static str| -> Duration {
        let mut fastest = Duration::MAX;
        for _ in 0..3 {
            let begin = Instant::now();
            let refused = log_in_past_limits(&server, Some(name), "wrong password").await;
            assert!(matches!(refused, Err(AdminError::WrongPassword)), "{name}");
            fastest = fastest.min(begin.elapsed());
        }
        fastest
    };
    let known = fastest("Active").await;
    for name in ["Nobody", "Invited", "Locked"] {
        // Without a comparison it would be a small part of it.
        let unknown = fastest(name).await;
        assert!(unknown > known / 3, "{name}: {unknown:?} against {known:?}");
    }
    server.stop().await;
}

#[tokio::test]
async fn a_member_cannot_buy_guesses_at_the_admins_password() {
    let server = Server::start("guesses").await;
    let admin = server.set_up().await;
    server.member(&admin, "Anna", &[]).await;
    let guess = || server.log_in("wrong password");
    for _ in 0..9 {
        assert_eq!(guess().await.status, 403);
        // Neither clears the count nor uses it up.
        let own = server.sign_in("Anna", MEMBER_PASSWORD).await;
        assert_eq!(own.status, 200);
    }
    assert_eq!(guess().await.status, 403);
    assert_eq!(guess().await.status, 429);
    assert_eq!(server.sign_in("Anna", MEMBER_PASSWORD).await.status, 429);
    server.stop().await;
}

#[tokio::test]
async fn wrong_invites_and_names_count_like_wrong_passwords() {
    let server = Server::start("guesses-of-all-kinds").await;
    let admin = server.set_up().await;
    let (_, code) = server.add_member(&admin, "Anna", &[]).await;
    for number in 0..5 {
        assert_eq!(server.join("wrong", MEMBER_PASSWORD).await.status, 403);
        let name = format!("nobody {number}");
        assert_eq!(server.sign_in(&name, PASSWORD).await.status, 403);
    }
    assert_eq!(server.join(&code, MEMBER_PASSWORD).await.status, 429);
    assert_eq!(server.log_in(PASSWORD).await.status, 429);
    server.stop().await;
}

/// The cookie of a browser one person signed in with takes nobody else past the limit.
#[tokio::test]
async fn a_known_browser_is_known_for_one_person() {
    let server = Server::start("browser-of-one").await;
    let admin = server.set_up().await;
    server.member(&admin, "Anna", &[]).await;
    server.member(&admin, "Bert", &[]).await;
    let browser = known_browser(&server.sign_in("Anna", MEMBER_PASSWORD).await);
    for _ in 0..10 {
        assert_eq!(server.log_in("wrong password").await.status, 403);
    }
    let with_cookie = |name: &str, password: &str| {
        let body = json!({ "name": name, "password": password });
        server.post("/login", &browser, body)
    };
    assert_eq!(with_cookie("Anna", MEMBER_PASSWORD).await.status, 200);
    assert_eq!(with_cookie("Bert", MEMBER_PASSWORD).await.status, 429);
    assert_eq!(with_cookie("", PASSWORD).await.status, 429);
    server.stop().await;
}

#[tokio::test]
async fn locking_removing_and_a_new_invite_end_every_session_at_once() {
    let server = Server::start("ends").await;
    let admin = server.set_up().await;
    let (id, first) = server.member(&admin, "Anna", &[]).await;
    let second = server.sign_in("Anna", MEMBER_PASSWORD).await.cookie();
    let signed_out = async |cookies: &[&str]| {
        for cookie in cookies {
            assert_eq!(server.session_state(cookie).await, "signed_out");
            assert_eq!(server.get("/overview", cookie).await.status, 401);
        }
    };
    let lock = |locked: bool| {
        let path = format!("/members/{id}/locked");
        let admin = &admin;
        let server = &server;
        async move {
            server
                .web(
                    "PUT",
                    &path,
                    admin,
                    json!({ "locked": locked, "password": PASSWORD }),
                )
                .await
        }
    };
    assert_eq!(lock(true).await.status, 204);
    assert_eq!(sessions_of(&server, id).await, 0);
    signed_out(&[&first, &second]).await;
    assert_eq!(server.sign_in("Anna", MEMBER_PASSWORD).await.status, 403);
    assert_eq!(lock(false).await.status, 204);
    signed_out(&[&first, &second]).await;

    let third = server.sign_in("Anna", MEMBER_PASSWORD).await.cookie();
    server.turn_on(&third, MEMBER_PASSWORD).await;
    let invite = format!("/members/{id}/invite");
    let code = server
        .post(&invite, &admin, json!({ "password": PASSWORD }))
        .await
        .body["code"]
        .clone();
    signed_out(&[&third]).await;
    assert_eq!(server.sign_in("Anna", MEMBER_PASSWORD).await.status, 403);
    // One that is locked cannot come in through an invite either.
    assert_eq!(lock(true).await.status, 204);
    let new = "another password of hers";
    assert_eq!(
        server.join(code.as_str().unwrap(), new).await.code(),
        "invite"
    );
    assert_eq!(lock(false).await.status, 204);
    let joined = server.join(code.as_str().unwrap(), new).await;
    assert_eq!(
        joined.status, 200,
        "the second factor went with the password"
    );
    let fourth = joined.cookie();
    assert_eq!(server.session_state(&fourth).await, "signed_in");

    let path = format!("/members/{id}");
    let remove = || server.web("DELETE", &path, &admin, Value::Null);
    assert_eq!(remove().await.status, 204);
    signed_out(&[&fourth]).await;
    assert_eq!(remove().await.status, 404);
    assert_eq!(server.session_state(&admin).await, "signed_in");
    server.stop().await;
}

/// Whichever comes first: no session of the old password or of a member that is locked or gone is
/// left.
#[tokio::test]
async fn signing_in_at_the_same_time_leaves_no_session() {
    let server = Server::start("sign-in-races").await;
    let admin = server.set_up().await;
    let members = &server.app.members;
    for round in 0..4 {
        for way in ["lock", "remove", "invite"] {
            let name = format!("{way} {round}");
            let (id, _) = server.member(&admin, &name, &[]).await;
            let end = async {
                // Into the middle of the comparison of the password.
                tokio::time::sleep(Duration::from_millis(round * 15)).await;
                match way {
                    "lock" => members
                        .set_locked(id, true, Asked::Trusted, now_ms())
                        .await
                        .unwrap(),
                    "remove" => members.remove(id, now_ms()).await.unwrap(),
                    _ => drop(members.invite(id, Asked::Trusted, now_ms()).await.unwrap()),
                }
            };
            let log_in = || log_in_past_limits(&server, Some(&name), MEMBER_PASSWORD);
            let (one, two, ()) = tokio::join!(log_in(), log_in(), end);
            assert_eq!(sessions_of(&server, id).await, 0, "{name}");
            for session in [one, two].into_iter().flatten() {
                assert!(is_over(&server, &session).await);
            }
        }
    }
    server.stop().await;
}

#[tokio::test]
async fn an_invite_used_twice_at_once_works_once() {
    let server = Server::start("invite-race").await;
    let admin = server.set_up().await;
    let (id, code) = server.add_member(&admin, "Anna", &[]).await;
    let (one, two) = tokio::join!(
        server.join(&code, MEMBER_PASSWORD),
        server.join(&code, "somebody else's password")
    );
    let mut answers = [one.status, two.status];
    answers.sort_unstable();
    assert_eq!(answers, [200, 403]);
    assert_eq!(sessions_of(&server, id).await, 1);
    server.stop().await;
}

#[tokio::test]
async fn a_member_changes_only_their_own_password() {
    let server = Server::start("own-password").await;
    let admin = server.set_up().await;
    let (id, anna) = server.member(&admin, "Anna", &[]).await;
    let (_, bert) = server.member(&admin, "Bert", &[]).await;
    let invite = server.invite(&admin).await;
    let other = server.sign_in("Anna", MEMBER_PASSWORD).await.cookie();
    let new = "a whole new password";
    let change = |old: &str| {
        let body = json!({ "old": old, "new": new });
        server.post("/password", &anna, body)
    };
    assert_eq!(change(PASSWORD).await.code(), "wrong_password");
    let late = log_in_past_limits(&server, Some("Anna"), MEMBER_PASSWORD);
    let (changed, late) = tokio::join!(change(MEMBER_PASSWORD), late);
    assert_eq!(changed.status, 204);
    if let Ok(session) = late {
        assert!(is_over(&server, &session).await);
    }
    assert_eq!(sessions_of(&server, id).await, 1);
    for (cookie, state) in [
        (&anna, "signed_in"),
        (&other, "signed_out"),
        (&bert, "signed_in"),
        (&admin, "signed_in"),
    ] {
        assert_eq!(server.session_state(cookie).await, state);
    }
    assert_eq!(server.sign_in("Anna", MEMBER_PASSWORD).await.status, 403);
    assert_eq!(server.sign_in("Anna", new).await.status, 200);
    assert_eq!(server.sign_in("Bert", MEMBER_PASSWORD).await.status, 200);
    assert_eq!(server.log_in(PASSWORD).await.status, 200);
    // The invites for devices are the admin's.
    let enrolled = server.agent("POST", "/enroll", "", enrollment(&invite.code));
    assert_eq!(enrolled.await.status, 200);
    server.stop().await;
}

#[tokio::test]
async fn everybody_has_a_second_factor_of_their_own() {
    let server = Server::start("own-factor").await;
    let admin = server.set_up().await;
    let (id, anna) = server.member(&admin, "Anna", &[]).await;
    let other = server.sign_in("Anna", MEMBER_PASSWORD).await.cookie();
    let password = json!({ "password": MEMBER_PASSWORD });
    let begun = server.post("/second-factor/begin", &anna, password).await;
    assert!(begun.body["uri"]
        .as_str()
        .unwrap()
        .contains(":Anna?secret="));

    let (secret, codes) = server.turn_on(&anna, MEMBER_PASSWORD).await;
    assert_eq!(server.session_state(&other).await, "signed_out");
    assert_eq!(server.session_state(&admin).await, "signed_in");
    let factor = server.get("/second-factor", &admin).await.body;
    assert_eq!(factor["enabled"], false);
    assert_eq!(server.log_in(PASSWORD).await.status, 200);
    let (admin_secret, admin_codes) = server.turn_on(&admin, PASSWORD).await;
    assert_eq!(server.session_state(&anna).await, "signed_in");

    let log_in = |name: &str, password: &str, code: &str| {
        let body = json!({ "name": name, "password": password, "code": code });
        server.post("/login", "", body)
    };
    let needed = server.sign_in("Anna", MEMBER_PASSWORD).await;
    assert_eq!((needed.status, needed.code()), (401, "code_needed"));
    assert_eq!(needed.header("set-cookie"), None);
    // A code of one is none of the other.
    for code in [&admin_codes[0], &app_code(&admin_secret, now_ms())] {
        assert_eq!(log_in("Anna", MEMBER_PASSWORD, code).await.code(), "code");
    }
    assert_eq!(log_in("", PASSWORD, &codes[0]).await.code(), "code");
    let code = app_code(&secret, now_ms());
    assert_eq!(log_in("Anna", MEMBER_PASSWORD, &code).await.status, 200);
    assert_eq!(log_in("Anna", MEMBER_PASSWORD, &codes[0]).await.status, 200);
    assert_eq!(log_in("", PASSWORD, &admin_codes[0]).await.status, 200);

    let listed = server.get("/members", &admin).await.body;
    assert_eq!(listed[0]["second_factor"], true);
    let path = format!("/members/{id}/second-factor/disable");
    let removed = json!({ "password": PASSWORD, "code": admin_codes[1] });
    let removed = server.post(&path, &admin, removed).await;
    assert_eq!(removed.status, 204);
    assert_eq!(server.sign_in("Anna", MEMBER_PASSWORD).await.status, 200);
    assert_eq!(server.log_in(PASSWORD).await.code(), "code_needed");
    server.stop().await;
}

#[tokio::test]
async fn a_member_locks_only_themselves_out_with_their_browsers() {
    let server = Server::start("browsers-of-a-member").await;
    let admin = server.set_up().await;
    server.member(&admin, "Anna", &[]).await;
    let mut browsers = Vec::new();
    for _ in 0..21 {
        browsers.push(known_browser(
            &server.sign_in("Anna", MEMBER_PASSWORD).await,
        ));
    }
    let sign_in = async |browser: &str, password: &str| {
        let body = json!({ "name": "Anna", "password": password });
        server.post("/login", browser, body).await.status
    };
    for browser in &browsers[..20] {
        for _ in 0..10 {
            assert_eq!(sign_in(browser, "wrong password").await, 403);
        }
        assert_eq!(sign_in(browser, MEMBER_PASSWORD).await, 429);
    }
    assert_eq!(server.log_in(PASSWORD).await.status, 200, "a new browser");
    // More browsers are not more guesses.
    assert_eq!(sign_in(&browsers[20], MEMBER_PASSWORD).await, 429);
    server.stop().await;
}

/// One password is checked at a time: many sign-ins of one person wait for each other, not the
/// others for all of them.
#[tokio::test]
async fn many_sign_ins_of_a_member_hold_up_nobody_else() {
    let server = Arc::new(Server::start("many-sign-ins").await);
    let admin = server.set_up().await;
    server.member(&admin, "Anna", &[]).await;
    let mut hers = JoinSet::new();
    for _ in 0..40 {
        let server = server.clone();
        hers.spawn(async move {
            let token = log_in_past_limits(&server, Some("Anna"), MEMBER_PASSWORD).await;
            token.unwrap();
        });
    }
    // Until all of them wait.
    hers.join_next().await.unwrap().unwrap();
    log_in_past_limits(&server, None, PASSWORD).await.unwrap();
    let mut before = 1;
    while hers.try_join_next().is_some() {
        before += 1;
    }
    assert!(before < 10, "{before} came first");
    hers.join_all().await;
    let server = Arc::try_unwrap(server).ok().expect("nobody has it");
    server.stop().await;
}

/// Whoever had the admin's password may have made one, also for a member.
#[tokio::test]
async fn a_new_start_for_the_admin_ends_the_open_invites_of_members() {
    let server = Server::start("invites-end").await;
    let admin = server.set_up().await;
    let (_, code) = server.add_member(&admin, "Anna", &[]).await;
    let body = json!({ "old": PASSWORD, "new": PASSWORD });
    let changed = server.post("/password", &admin, body).await;
    assert_eq!(changed.status, 204, "{}", changed.text);
    assert_eq!(server.join(&code, MEMBER_PASSWORD).await.status, 403);

    let (_, code) = server.add_member(&admin, "Bert", &[]).await;
    let (_, codes) = server.turn_on(&admin, PASSWORD).await;
    assert_eq!(server.join(&code, MEMBER_PASSWORD).await.status, 403);

    let cleo = json!({ "name": "Cleo", "devices": [], "password": PASSWORD, "code": codes[0] });
    let cleo = server.post("/members", &admin, cleo).await.body;
    let (id, code) = (
        cleo["member_id"].as_i64().unwrap(),
        cleo["code"].as_str().unwrap(),
    );
    server.app.admin.forget_password().await.unwrap();
    assert_eq!(server.join(code, MEMBER_PASSWORD).await.status, 403);
    let invite = server
        .app
        .members
        .invite(id, Asked::Trusted, now_ms())
        .await
        .unwrap();
    let joined = server.join(&invite.code, MEMBER_PASSWORD).await;
    assert_eq!(joined.status, 200, "a new one works");
    server.stop().await;
}

#[tokio::test]
async fn whoever_resets_the_admins_password_leaves_the_members_alone() {
    let server = Server::start("reset-and-members").await;
    let admin = server.set_up().await;
    let (_, anna) = server.member(&admin, "Anna", &[]).await;
    let (secret, _) = server.turn_on(&anna, MEMBER_PASSWORD).await;
    server.turn_on(&admin, PASSWORD).await;
    server.app.admin.forget_password().await.unwrap();
    assert_eq!(server.get("/overview", &admin).await.status, 401);
    assert_eq!(server.session_state(&anna).await, "signed_in");
    let code = app_code(&secret, now_ms());
    let body = json!({ "name": "Anna", "password": MEMBER_PASSWORD, "code": code });
    assert_eq!(server.post("/login", "", body).await.status, 200);
    let admins = server.app.admin.second_factor(Person::Admin).await.unwrap();
    assert!(!admins.enabled);
    server.stop().await;
}

#[tokio::test]
async fn the_admin_gives_names_and_devices_that_there_are() {
    let server = Server::start("member-settings").await;
    let admin = server.set_up().await;
    let device = add_job(&server.app.store, 1).await.device;
    let (id, _) = server.member(&admin, "Anna", &[device, device]).await;
    server.add_member(&admin, "Bert", &[]).await;
    let listed = server.get("/members", &admin).await.body;
    assert_eq!(listed[0]["devices"], json!([device]));

    let change = |name: &str, devices: &[i64]| {
        let body = json!({ "name": name, "devices": devices, "password": PASSWORD });
        let path = format!("/members/{id}");
        let (server, admin) = (&server, &admin);
        async move { server.web("PUT", &path, admin, body).await }
    };
    for (name, devices, status, code) in [
        ("bert", &[device][..], 409, "name"),
        ("Admin", &[device], 422, "member"),
        ("", &[device], 422, "member"),
        ("Anna", &[device, 99], 422, "member"),
    ] {
        let refused = change(name, devices).await;
        assert_eq!((refused.status, refused.code()), (status, code), "{name}");
    }
    let listed = server.get("/members", &admin).await.body;
    assert_eq!(listed[0]["devices"], json!([device]), "refused as a whole");
    assert_eq!(change("ANNA", &[]).await.status, 204);
    let listed = server.get("/members", &admin).await.body;
    assert_eq!(
        (&listed[0]["name"], &listed[0]["devices"]),
        (&json!("ANNA"), &json!([]))
    );

    // A device that goes takes the right to it along.
    assert_eq!(change("Anna", &[device]).await.status, 204);
    let path = format!("/devices/{device}");
    let gone = server.web("DELETE", &path, &admin, Value::Null).await;
    assert_eq!(gone.status, 204);
    let listed = server.get("/members", &admin).await.body;
    assert_eq!(listed[0]["devices"], json!([]));

    for number in 2..100 {
        server.add_member(&admin, &format!("m{number}"), &[]).await;
    }
    let body = json!({ "name": "one more", "devices": [] });
    let full = server.post("/members", &admin, body).await;
    assert_eq!((full.status, full.code()), (409, "too_many"));
    server.stop().await;
}

#[tokio::test]
async fn two_failed_sign_ins_at_once_are_noted_once_in_whatever_order_they_are_written() {
    let server = Server::start("activity-order").await;
    let admin = server.set_up().await;
    let now = now_ms();
    for at in [now, now - 1, now + 1] {
        server.app.activity.sign_in_failed(None, at).await;
    }
    let found = deeds(&server, &admin).await;
    let failed = found.iter().filter(|it| it["deed"] == "sign_in_failed");
    assert_eq!(failed.count(), 1);
    server.stop().await;
}

#[tokio::test]
async fn the_admin_reads_who_did_what() {
    let server = Server::start("activity").await;
    let admin = server.set_up().await;
    let (id, anna) = server.member(&admin, "Anna", &[]).await;
    for _ in 0..3 {
        server.sign_in("Anna", "wrong password").await;
        // It could be a password typed into the wrong field.
        server.sign_in("my secret password", "Anna").await;
    }
    // They are noted after the answer has gone.
    let mut found = Vec::new();
    for _ in 0..100 {
        found = deeds(&server, &admin).await;
        if found
            .iter()
            .filter(|it| it["deed"] == "sign_in_failed")
            .count()
            == 2
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let failed: Vec<&Value> = found
        .iter()
        .filter(|it| it["deed"] == "sign_in_failed")
        .map(|it| &it["member"])
        .collect();
    assert_eq!(
        failed.len(),
        2,
        "once an hour for each name there is, and once for the rest"
    );
    assert!(failed.contains(&&json!("Anna")) && failed.contains(&&Value::Null));
    // Nobody has that name, so it was not the admin either.
    let as_member = |it: &&Value| it["deed"] == "sign_in_failed" && it["role"] == "member";
    assert_eq!(found.iter().filter(as_member).count(), 2);
    assert!(!json!(found).to_string().contains("my secret"));

    let path = format!("/members/{id}");
    server.web("DELETE", &path, &admin, Value::Null).await;
    let found = deeds(&server, &admin).await;
    assert_eq!(found[0]["deed"], "member_removed");
    assert_eq!(
        (&found[0]["role"], &found[0]["about"]),
        (&json!("admin"), &json!("Anna"))
    );
    let joined = found
        .iter()
        .find(|it| it["role"] == "member" && it["deed"] == "signed_in");
    assert_eq!(joined.unwrap()["member"], "Anna", "outlives the member");
    assert_eq!(server.get("/activity", &anna).await.status, 401);

    let ids: Vec<i64> = found.iter().map(|it| it["id"].as_i64().unwrap()).collect();
    assert!(ids.is_sorted_by(|a, b| a > b));
    let page = format!("/activity?limit=2&before={}", ids[1]);
    let page = server.get(&page, &admin).await.body;
    let next: Vec<i64> = page
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["id"].as_i64().unwrap())
        .collect();
    assert_eq!(next, ids[2..4]);
    server.stop().await;
}

#[tokio::test]
async fn the_list_of_what_happened_stays_bounded() {
    let server = Server::start("activity-bounds").await;
    let pool = server.app.store.pool();
    let now = now_ms();
    let mut tx = pool.begin().await.unwrap();
    let mut write = async |who, deed, at| {
        hangar_backup_server::activity::note(&mut tx, who, deed, None, None, at)
            .await
            .unwrap();
    };
    let old = now - ACTIVITY_DAYS * DAY_MS;
    write(Person::Admin, Deed::SignedIn, old).await;
    write(Person::Admin, Deed::SignedIn, old + 1).await;
    // What a member does again within an hour is counted in one entry, later it is another.
    for _ in 0..5_010 {
        write(Person::Member(7), Deed::PasswordChanged, now).await;
    }
    write(Person::Member(7), Deed::PasswordChanged, now + HOUR_MS).await;
    for _ in 0..5_010 {
        write(Person::Admin, Deed::PasswordChanged, now).await;
    }
    tx.commit().await.unwrap();
    let told: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT count FROM activity WHERE member_id = 7 ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(told, [Some(5_010), None]);
    let count = async |deed: &str| -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM activity WHERE member_id IS NULL AND deed = ?")
            .bind(deed)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(count("password_changed").await, 5_000);
    assert_eq!(count("signed_in").await, 2, "one deed pushes no other out");
    server.app.activity.tidy(now).await.unwrap();
    assert_eq!(count("signed_in").await, 1);
    let most = server.app.activity.list(None, Some(9_999)).await.unwrap();
    assert_eq!(most.len(), 200);
    assert_eq!(
        server.app.activity.list(None, None).await.unwrap().len(),
        50
    );
    server.stop().await;
}

/// The database of the version before, with the rows of a server that was set up.
async fn as_before(root: &Path) {
    let path = root.join("data").join(DATABASE);
    let new = connect(&path).await;
    let meta: Vec<(String, Vec<u8>)> = sqlx::query_as("SELECT key, value FROM meta")
        .fetch_all(&new)
        .await
        .unwrap();
    let sessions: Vec<(Vec<u8>, i64, i64)> =
        sqlx::query_as("SELECT token_hash, created_ms, last_used_ms FROM sessions")
            .fetch_all(&new)
            .await
            .unwrap();
    let factor: (Vec<u8>, i64) = sqlx::query_as("SELECT sealed_key, last_step FROM second_factors")
        .fetch_one(&new)
        .await
        .unwrap();
    let codes: Vec<Vec<u8>> = sqlx::query_scalar("SELECT code_hash FROM recovery_codes")
        .fetch_all(&new)
        .await
        .unwrap();
    new.close().await;
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(root.join("data").join(format!("{DATABASE}{end}")));
    }
    std::fs::write(&path, b"").unwrap();
    let old = connect(&path).await;
    let mut before = sqlx::migrate!("./migrations");
    let all = before.migrations.iter();
    before.migrations = all.filter(|one| one.version < 15).cloned().collect();
    before.run(&old).await.unwrap();
    for (key, value) in meta {
        sqlx::query("INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT DO UPDATE SET value = excluded.value")
            .bind(key)
            .bind(value)
            .execute(&old)
            .await
            .unwrap();
    }
    for (token, created, used) in sessions {
        sqlx::query("INSERT INTO sessions (token_hash, created_ms, last_used_ms) VALUES (?, ?, ?)")
            .bind(token)
            .bind(created)
            .bind(used)
            .execute(&old)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO second_factor (id, sealed_key, last_step) VALUES (1, ?, ?)")
        .bind(factor.0)
        .bind(factor.1)
        .execute(&old)
        .await
        .unwrap();
    for code in codes {
        sqlx::query("INSERT INTO recovery_codes (code_hash) VALUES (?)")
            .bind(code)
            .execute(&old)
            .await
            .unwrap();
    }
    old.close().await;
}

#[tokio::test]
async fn everything_but_the_session_stays_through_the_update() {
    let server = Server::start("update-to-members").await;
    let admin = server.set_up().await;
    let (secret, codes) = server.turn_on(&admin, PASSWORD).await;
    server.stop().await;
    let root = folder_of("update-to-members");
    assert!(root.join("config").join(KEY_FILE).exists());
    as_before(&root).await;

    let server = Server::start_in(&root, true, Duration::from_millis(50)).await;
    // It was opened by the cookie alone.
    assert_eq!(server.session_state(&admin).await, "signed_out");
    assert_eq!(server.log_in(PASSWORD).await.code(), "code_needed");
    let body = json!({ "password": PASSWORD, "code": codes[5] });
    let admin = server.post("/login", "", body).await.cookie();
    let session = server.get("/session", &admin).await.body;
    assert_eq!(
        (&session["state"], &session["role"]),
        (&json!("signed_in"), &json!("admin"))
    );
    assert_eq!(
        server
            .get("/statistics?days=30&offset_minutes=0", &admin)
            .await
            .status,
        200
    );
    let left = server.get("/second-factor", &admin).await.body;
    assert_eq!(left, json!({ "enabled": true, "recovery_codes_left": 9 }));
    for code in [&app_code(&secret, now_ms()), &codes[3]] {
        let body = json!({ "password": PASSWORD, "code": code });
        assert_eq!(server.post("/login", "", body).await.status, 200);
    }
    let anna = json!({ "name": "Anna", "devices": [], "password": PASSWORD, "code": codes[4] });
    let added = server.post("/members", &admin, anna).await;
    assert_eq!(added.status, 200, "{}", added.text);
    server.stop().await;
}
