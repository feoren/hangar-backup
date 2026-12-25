//! Adding a computer (ADR 0004): programs for everyone, the list and the installer for the admin.

use std::path::PathBuf;
use std::time::Duration;

use hangar_backup_protocol::read_tag;
use hangar_backup_server::app::MAX_PROGRAM_DOWNLOADS;
use serde_json::{json, Value};

mod common;
use common::*;

const WINDOWS: &str = "hangar-backup-agent-windows-x86_64.exe";
const LINUX: &str = "hangar-backup-agent-linux-x86_64";
/// Larger than a piece the server reads at a time, and no text.
fn program(seed: u8) -> Vec<u8> {
    (0..700_000u32)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// The folder `Server::start` names; created only now.
fn agents(test: &str) -> PathBuf {
    let folder = common::folder_of(test).join("agents");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

async fn download(server: &Server, name: &str) -> Answer {
    server
        .raw("GET", &format!("/downloads/{name}"), "", "")
        .await
}

fn installer(target: &str, invite: &str) -> (String, Value) {
    (format!("/installers/{target}"), json!({ "invite": invite }))
}

#[tokio::test]
async fn programs_are_served_to_everyone_by_their_name_only() {
    let server = Server::start("programs").await;
    let folder = agents("programs");
    let linux = program(1);
    std::fs::write(folder.join(LINUX), &linux).unwrap();
    std::fs::write(folder.join("secret.txt"), b"not for you").unwrap();
    std::fs::create_dir(folder.join("hangar-backup-agent-linux-aarch64")).unwrap();
    std::fs::write(folder.join("hangar-backup-tray-linux-x86_64"), b"no tray").unwrap();

    let answer = download(&server, LINUX).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.bytes, linux);
    assert_eq!(
        answer.header("content-length"),
        Some(linux.len().to_string().as_str())
    );
    assert_eq!(
        answer.header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(
        answer.header("content-disposition"),
        Some(format!("attachment; filename=\"{LINUX}\"").as_str())
    );
    assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));

    for name in [
        "secret.txt",
        "..%2Fconfig%2Fserver.pem",
        "..%2F..%2Fconfig%2Fserver.pem",
        "hangar-backup-tray-linux-x86_64",
        "hangar-backup-agent-linux-aarch64",
        WINDOWS,
        "hangar-backup-agent-linux-x86_64%00",
        "a/b",
    ] {
        let answer = download(&server, name).await;
        assert_eq!(answer.status, 404, "{name}");
        assert!(!answer.text.contains("not for you"), "{name}");
        assert!(!answer.text.contains("<html"), "{name}: not the web page");
    }
    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_is_no_program() {
    let server = Server::start("program-link").await;
    let folder = agents("program-link");
    let outside = folder.parent().unwrap().join("outside");
    std::fs::write(&outside, b"outside the folder").unwrap();
    std::os::unix::fs::symlink(&outside, folder.join(LINUX)).unwrap();
    assert_eq!(download(&server, LINUX).await.status, 404);
    let cookie = server.set_up().await;
    let list = server.web("GET", "/downloads", &cookie, Value::Null).await;
    assert_eq!(list.body["targets"], json!([]));
    server.stop().await;
}

#[tokio::test]
async fn the_list_names_what_is_there_the_pin_and_the_fingerprint() {
    let server = Server::start("downloads").await;
    let cookie = server.set_up().await;
    let list = server.web("GET", "/downloads", &cookie, Value::Null).await;
    assert_eq!(list.status, 200);
    assert_eq!(list.body["targets"], json!([]));
    let folder = agents("downloads");
    std::fs::write(folder.join(LINUX), b"ELF").unwrap();
    std::fs::write(folder.join(WINDOWS), b"MZ").unwrap();
    std::fs::write(folder.join("hangar-backup-tray-windows-x86_64.exe"), b"MZ").unwrap();
    let list = server.web("GET", "/downloads", &cookie, Value::Null).await;
    assert_eq!(
        list.body["targets"],
        json!(["windows-x86_64", "linux-x86_64"])
    );
    let pin = list.body["pin"].as_str().unwrap();
    assert_eq!(Some(pin), server.app.pin.as_deref());
    assert!(pin.starts_with("sha256//") && pin.ends_with('='), "{pin}");
    // As the log says it: that of the certificate this connection was made with.
    let fingerprint = list.body["fingerprint"].as_str().unwrap();
    assert_eq!(fingerprint, server.fingerprint.to_string());
    let is_hex = |letter: char| matches!(letter, '0'..='9' | 'a'..='f');
    assert!(fingerprint.len() == 64 && fingerprint.chars().all(is_hex));

    let answer = server.web("GET", "/downloads", "", Value::Null).await;
    assert_eq!((answer.status, answer.code()), (401, "signed_out"));
    server.stop().await;
}

#[tokio::test]
async fn behind_a_proxy_there_is_no_pin_and_no_fingerprint() {
    let root = root("downloads-proxy");
    let hold = Duration::from_millis(50);
    let server = Server::start_with(&root, false, Some("https://nas.example"), hold).await;
    let cookie = server.set_up().await;
    let list = server.web("GET", "/downloads", &cookie, Value::Null).await;
    assert_eq!(list.status, 200);
    assert_eq!(list.body["pin"], Value::Null);
    assert_eq!(list.body["fingerprint"], Value::Null);
    server.stop().await;
}

#[tokio::test]
async fn the_installer_is_the_agent_with_the_invite_behind_it() {
    let server = Server::start("installer").await;
    let cookie = server.set_up().await;
    let folder = agents("installer");
    let windows = program(2);
    std::fs::write(folder.join(WINDOWS), &windows).unwrap();
    std::fs::write(folder.join(LINUX), b"ELF").unwrap();
    let invite = server.invite(&cookie).await.to_string();

    let (path, body) = installer("windows-x86_64", &invite);
    let answer = server.web("POST", &path, &cookie, body).await;
    assert_eq!(answer.status, 200);
    let (found, size) = read_tag(&answer.bytes).unwrap();
    assert_eq!(found, invite);
    assert_eq!(answer.bytes.len() - size, windows.len());
    assert_eq!(answer.bytes[..windows.len()], windows[..]);
    assert_eq!(
        answer.header("content-length"),
        Some(answer.bytes.len().to_string().as_str())
    );
    assert_eq!(
        answer.header("content-disposition"),
        Some("attachment; filename=\"hangar-backup-setup.exe\"")
    );
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));

    // Nothing else, and the invite in no answer that refuses it.
    let secret = invite_code(&invite);
    let wrong = format!("{invite}!");
    for (target, invite, status, code) in [
        ("windows-x86_64", wrong.as_str(), 422, "invite"),
        ("windows-x86_64", "", 422, "invite"),
        ("windows-aarch64", invite.as_str(), 404, "not_found"),
        ("linux-x86_64", invite.as_str(), 404, "not_found"),
        ("windows-arm", invite.as_str(), 404, "not_found"),
        ("..%2F..%2Fconfig", invite.as_str(), 404, "not_found"),
    ] {
        let (path, body) = installer(target, invite);
        let answer = server.web("POST", &path, &cookie, body).await;
        assert_eq!((answer.status, answer.code()), (status, code), "{target}");
        assert!(!answer.text.contains(&secret), "{target}");
    }
    let (path, _) = installer("windows-x86_64", &invite);
    let unknown = json!({ "invite": invite, "more": 1 });
    let answer = server.web("POST", &path, &cookie, unknown).await;
    assert_eq!(answer.status, 422);
    assert!(!answer.text.contains(&secret));

    // Only for the admin, and only from the web interface.
    let (path, body) = installer("windows-x86_64", &invite);
    let answer = server.web("POST", &path, "", body.clone()).await;
    assert_eq!((answer.status, answer.code()), (401, "signed_out"));
    let headers = format!("Cookie: {cookie}\r\nContent-Type: application/json\r\n");
    let answer = server
        .raw(
            "POST",
            &format!("/api/v1{path}"),
            &headers,
            &body.to_string(),
        )
        .await;
    assert_eq!((answer.status, answer.code()), (403, "header"));
    server.stop().await;
}

/// The secret part of an invite, as it would show up in a text.
fn invite_code(invite: &str) -> String {
    let code = invite
        .split_once("/invite#")
        .map_or(invite, |(_, code)| code);
    code.split('.').next().unwrap_or(code).to_owned()
}

#[tokio::test]
async fn too_many_downloads_at_once_wait_their_turn() {
    let server = Server::start("program-busy").await;
    let cookie = server.set_up().await;
    let folder = agents("program-busy");
    std::fs::write(folder.join(LINUX), b"ELF").unwrap();
    std::fs::write(folder.join(WINDOWS), b"MZ").unwrap();
    let invite = server.invite(&cookie).await.to_string();
    let taken = server
        .app
        .program_downloads
        .clone()
        .try_acquire_many_owned(MAX_PROGRAM_DOWNLOADS as u32)
        .unwrap();
    let answer = download(&server, LINUX).await;
    assert_eq!((answer.status, answer.code()), (503, "busy"));
    assert_eq!(answer.header("retry-after"), Some("10"));
    let (path, body) = installer("windows-x86_64", &invite);
    let answer = server.web("POST", &path, &cookie, body).await;
    assert_eq!((answer.status, answer.code()), (503, "busy"));
    drop(taken);
    assert_eq!(download(&server, LINUX).await.bytes, b"ELF");
    // Each place comes back once its program is sent.
    for _ in 0..MAX_PROGRAM_DOWNLOADS + 1 {
        assert_eq!(download(&server, LINUX).await.status, 200);
    }
    server.stop().await;
}
