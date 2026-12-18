//! A file that another program holds open comes back from a backup of its folder: read from a
//! shadow copy, restored, and compared with what it was (contents, name, time). Windows only.
//!
//! Making a shadow copy takes administrator rights. Without them the test says so and ends, unless
//! `HANGAR_REQUIRE_VSS` is `1` (the CI runner is an administrator), where that is a failure.
#![cfg(windows)]

use std::fs;
use std::os::windows::fs::OpenOptionsExt as _;
use std::time::{Duration, UNIX_EPOCH};

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::BackupKind;

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_locked_file_is_backed_up_from_a_shadow_copy_and_restored() {
    let dir = TempDir::new("shadow-locked");
    let source = dir.path().join("source");
    let locked = source.join("locked ä.db");
    let content = noise(3_000_000, 7);
    write(&source.join("plain.txt"), b"nobody holds this");
    write(&locked, &content);
    let old = UNIX_EPOCH + Duration::new(1_100_000_000, 987_654_300);
    fs::File::options()
        .write(true)
        .open(&locked)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let before = fs::metadata(&locked).unwrap().modified().unwrap();
    let before_ns = before.duration_since(UNIX_EPOCH).unwrap().as_nanos() as i64;

    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;

    // As a database does while it runs: open for writing, shared with nobody.
    let holder = fs::OpenOptions::new()
        .write(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    assert!(fs::File::open(&locked).is_err(), "the file is locked");
    let run = server.back_up_kind(job, BackupKind::Full).await;
    let things = server.read_back(run.id).await;
    let path = dir.protocol("source/locked ä.db");
    let plain = dir.protocol("source/plain.txt");
    assert!(things.contains_key(&plain), "what is not locked is there");
    let Some(saved) = things.get(&path) else {
        // No right to make a shadow copy: the file is named in a warning and the run says so.
        let required = std::env::var("HANGAR_REQUIRE_VSS").is_ok_and(|value| value == "1");
        assert!(!required, "a shadow copy is required here: {run:?}");
        assert_eq!(run.state, hangar_backup_protocol::RunState::Warnings);
        assert_eq!(run.stats.files_skipped, 1, "{run:?}");
        eprintln!("SKIPPED, no shadow copy possible here: {run:?}");
        drop(holder);
        agent.stop().await.unwrap();
        server.stop().await;
        return;
    };
    assert_eq!(saved.content.as_deref(), Some(content.as_slice()));
    assert_eq!(saved.modified_ns, before_ns);
    assert_eq!(run.stats.files_skipped, 0, "{run:?}");
    drop(holder);

    // The part that counts: it comes back.
    let request = RestoreRequest {
        device_id: None,
        paths: Vec::new(),
        target: RestoreTarget::Folder {
            path: dir.protocol("new"),
        },
        existing: Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    let command = server.order_restore(run.id, request).await;
    match server.answer(command).await {
        CommandResult::Restored { files, failed, .. } => assert_eq!((files, failed), (2, 0)),
        other => panic!("{other:?}"),
    }
    let drive_less = dir.protocol("source").replacen(':', "", 1);
    let restored = dir
        .path()
        .join("new")
        .join(drive_less.trim_start_matches('/'));
    assert_eq!(fs::read(restored.join("locked ä.db")).unwrap(), content);
    let time = fs::metadata(restored.join("locked ä.db"))
        .unwrap()
        .modified();
    assert_eq!(time.unwrap(), before);
    assert_eq!(
        fs::read(restored.join("plain.txt")).unwrap(),
        b"nobody holds this"
    );
    agent.stop().await.unwrap();
    server.stop().await;
}
