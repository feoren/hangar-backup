//! Disks that are really full: a small file system of its own, the real server and the real agent.
//! `tools/hardening/run.sh` mounts the file systems and runs these.

#![cfg(target_os = "linux")]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::{reason, BackupKind, RunState};
use support::real::*;
use support::{settings, Agent, TempDir};

const MB: u64 = 1024 * 1024;

/// An empty folder on the small file system that the variable names.
fn small(variable: &str, test: &str) -> PathBuf {
    let mount = std::env::var_os(variable)
        .unwrap_or_else(|| panic!("{variable} names no small file system: run tools/hardening"));
    let root = PathBuf::from(mount).join(test);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn free(folder: &Path) -> u64 {
    let out = std::process::Command::new("df")
        .args(["--output=avail", "-B1"])
        .arg(folder)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().nth(1).unwrap().trim().parse().unwrap()
}

/// Takes all room but `leave` bytes, as another program on the same disk would.
fn fill(folder: &Path, leave: u64) -> PathBuf {
    let path = folder.join("other-programs-data");
    let mut file = fs::File::create(&path).unwrap();
    let block = vec![0x17; 65536];
    while free(folder) > leave + MB {
        file.write_all(&block).unwrap();
    }
    let small = [0x17; 4096];
    while free(folder) > leave {
        if file.write_all(&small).is_err() {
            break;
        }
    }
    path
}

/// Every file below `folder` with this ending.
fn left_over(folder: &Path, ending: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(left_over(&path, ending));
        } else if path.to_string_lossy().ends_with(ending) {
            found.push(path);
        }
    }
    found
}

/// Reads everything through, as the admin's check does, and returns what is damaged.
async fn damaged(server: &Server) -> u64 {
    let check = &server.app.check;
    check.start(now_ms()).await.unwrap();
    for _ in 0..600 {
        let status = check.status(&server.app.store).await.unwrap();
        if status.running.is_none() {
            return status.last.expect("a check went through").damaged;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the check did not end");
}

fn expected(dir: &TempDir) -> BTreeMap<String, Thing> {
    let mut things = BTreeMap::new();
    on_disk(
        &dir.path().join("source"),
        &dir.protocol("source"),
        &mut things,
    );
    things
}

/// With the server's own reserve of 1 GiB the file system has to be a little larger than that.
fn disk_for(reserve: Option<u64>) -> &'static str {
    match reserve {
        Some(_) => "HB_SMALL_SERVER",
        None => "HB_RESERVE_SERVER",
    }
}

/// The server's disk fills up in the middle of a backup. `reserve`: what the server leaves free
/// by itself; 0 lets the operating system refuse the write.
async fn a_backup_until_full(test: &str, reserve: Option<u64>) {
    let disk = small(disk_for(reserve), test);
    let dir = TempDir::new(test);
    let source = dir.path().join("source");
    for n in 0..20 {
        write(&source.join(format!("{n}.bin")), &noise(100_000, n + 1));
    }
    let server = Server::start_leaving(&disk, "127.0.0.1:0", reserve).await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    let first = server.back_up_kind(job, BackupKind::Full).await;
    assert_eq!(first.state, RunState::Succeeded);
    let old = expected(&dir);

    let filler = fill(&disk, reserve.map_or(1024 * MB, |_| 0) + 6 * MB);
    for n in 0..30 {
        write(
            &source.join(format!("new {n}.bin")),
            &noise(1_000_000, n + 100),
        );
    }
    let full = server.back_up_kind(job, BackupKind::Full).await;
    assert_eq!(full.state, RunState::Failed);
    assert!(!full.restorable, "half a backup is offered");
    let report = server.app.store.report(full.id).await.unwrap();
    let message = report.message.clone().unwrap_or_default();
    let data = disk.join("server/data");
    assert_eq!(
        left_over(&data.join("chunks/tmp"), ""),
        Vec::<PathBuf>::new()
    );
    assert!(server.read_back(first.id).await == old, "the old backup");
    assert_eq!(damaged(&server).await, 0);

    fs::remove_file(filler).unwrap();
    let third = server.back_up_kind(job, BackupKind::Incremental).await;
    assert_eq!(third.state, RunState::Succeeded);
    assert!(server.read_back(third.id).await == expected(&dir));
    agent.stop().await.unwrap();
    server.stop().await;
    let _ = fs::remove_dir_all(&disk);

    // Last, so that everything above is checked whatever the words are.
    assert!(message.contains("server's disk is full"), "{message}");
    let code = report.reason.map(|reason| reason.code);
    assert_eq!(
        code.as_deref(),
        Some(reason::SERVER_DISK_FULL),
        "the web interface has to say that the server's disk is full"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a small file system: tools/hardening/run.sh"]
async fn the_operating_system_refuses_a_write_of_the_server() {
    a_backup_until_full("full-enospc", Some(0)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a file system a little above 1 GiB: tools/hardening/run.sh"]
async fn the_server_stops_at_its_reserve_of_a_real_disk() {
    a_backup_until_full("full-reserve", None).await;
}

/// Nothing is left at all: reading, deleting, the sweep, a restart and the database. `reserve`: as
/// above; with the usual one the room for the database is still there when backups stop.
async fn deleting_on_a_full_disk(test: &str, reserve: Option<u64>) {
    let disk = small(disk_for(reserve), test);
    let dir = TempDir::new(test);
    let source = dir.path().join("source");
    write(&source.join("kept.bin"), &noise(200_000, 1));
    write(&source.join("goes.bin"), &noise(3_000_000, 2));
    let server = Server::start_leaving(&disk, "127.0.0.1:0", reserve).await;
    let address = server.address.to_string();
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    let first = server.back_up(job).await;
    fs::remove_file(source.join("goes.bin")).unwrap();
    let second = server.back_up(job).await;
    let now = expected(&dir);
    agent.stop().await.unwrap();

    let filler = fill(&disk, reserve.map_or(1024 * MB - MB, |_| 0));
    let mut troubles = Vec::new();
    assert!(server.read_back(second).await == now, "reading, disk full");
    if let Err(error) = server.app.store.delete_snapshot(first).await {
        troubles.push(format!("delete: {error}"));
    } else {
        match server.app.store.sweep().await {
            Ok(swept) => eprintln!("sweep on a full disk: {swept:?}"),
            Err(error) => troubles.push(format!("sweep: {error}")),
        }
    }
    if let Err(error) = server
        .app
        .commands
        .order_run(job, BackupKind::Full, now_ms())
        .await
    {
        eprintln!("an order on a full disk: {error}");
    }
    // A restart on the full disk.
    eprintln!("MEASURED on a full disk, before the restart: {troubles:?}");
    server.stop().await;
    let server = Server::start_leaving(&disk, &address, reserve).await;
    assert!(server.read_back(second).await == now, "after the restart");

    fs::remove_file(filler).unwrap();
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let third = server.back_up(job).await;
    assert!(server.read_back(third).await == now);
    assert_eq!(damaged(&server).await, 0);
    agent.stop().await.unwrap();
    server.stop().await;
    let _ = fs::remove_dir_all(&disk);
    assert_eq!(troubles, Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a file system a little above 1 GiB: tools/hardening/run.sh"]
async fn what_is_deleted_makes_room_when_backups_stopped_at_the_reserve() {
    deleting_on_a_full_disk("delete-reserve", None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a small file system: tools/hardening/run.sh"]
async fn the_server_lives_through_a_disk_with_no_byte_left() {
    deleting_on_a_full_disk("delete-none", Some(0)).await;
}

/// The computer's disk fills up while files come back: nothing half written under a real name, the
/// file that was there stays, and the reason is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a small file system: tools/hardening/run.sh"]
async fn a_restore_onto_a_full_disk_keeps_what_was_there() {
    let disk = small("HB_SMALL_TARGET", "restore");
    let dir = TempDir::new("full-target");
    let source = dir.path().join("source");
    write(&source.join("a.txt"), b"small");
    write(&source.join("big.bin"), &noise(6_000_000, 1));
    write(&source.join("z.txt"), b"after it");
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], Vec::new()).await;
    let snapshot = server.back_up(job).await;

    let folder = disk.join("target");
    let restored = folder.join(path.trim_start_matches('/'));
    write(&restored.join("big.bin"), b"the file that was there");
    let filler = fill(&disk, 2 * MB);
    let request = || RestoreRequest {
        device_id: None,
        paths: vec![path.clone()],
        target: RestoreTarget::Folder {
            path: folder.to_str().unwrap().into(),
        },
        existing: Existing::Overwrite,
        copy_label: None,
        offset_minutes: 0,
    };
    let command = server.order_restore(snapshot, request()).await;
    let CommandResult::Failed { reason: why, .. } = server.answer(command).await else {
        panic!("a restore onto a full disk succeeded");
    };
    assert_eq!(why.unwrap().code, reason::DISK_FULL);
    assert_eq!(
        fs::read(restored.join("big.bin")).unwrap(),
        b"the file that was there"
    );
    assert_eq!(left_over(&folder, ".tmp"), Vec::<PathBuf>::new());
    for entry in fs::read_dir(&restored).unwrap() {
        let name = entry.unwrap().file_name();
        if name != "big.bin" {
            let was = fs::read(source.join(&name)).unwrap();
            assert_eq!(fs::read(restored.join(&name)).unwrap(), was, "{name:?}");
        }
    }

    fs::remove_file(filler).unwrap();
    let command = server.order_restore(snapshot, request()).await;
    let answer = server.answer(command).await;
    assert!(
        matches!(answer, CommandResult::Restored { failed: 0, .. }),
        "{answer:?}"
    );
    assert!(fs::read(restored.join("big.bin")).unwrap() == noise(6_000_000, 1));
    agent.stop().await.unwrap();
    server.stop().await;
    let _ = fs::remove_dir_all(&disk);
}

/// Small files are written several at once, so several meet the full disk together.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a small file system: tools/hardening/run.sh"]
async fn many_small_files_onto_a_full_disk_leave_nothing_half_written() {
    const FILES: u64 = 60;
    let disk = small("HB_SMALL_TARGET", "restore-many");
    let dir = TempDir::new("full-many");
    let source = dir.path().join("source");
    for n in 0..FILES {
        write(&source.join(format!("{n:02}.bin")), &noise(200_000, n + 1));
    }
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], Vec::new()).await;
    let snapshot = server.back_up(job).await;

    let folder = disk.join("target");
    let restored = folder.join(path.trim_start_matches('/'));
    fs::create_dir(&folder).unwrap();
    let filler = fill(&disk, 3 * MB);
    let request = || RestoreRequest {
        device_id: None,
        paths: vec![path.clone()],
        target: RestoreTarget::Folder {
            path: folder.to_str().unwrap().into(),
        },
        existing: Existing::Overwrite,
        copy_label: None,
        offset_minutes: 0,
    };
    let command = server.order_restore(snapshot, request()).await;
    let CommandResult::Failed { reason: why, .. } = server.answer(command).await else {
        panic!("a restore onto a full disk succeeded");
    };
    assert_eq!(why.unwrap().code, reason::DISK_FULL);
    let names: Vec<_> = fs::read_dir(&restored)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        !names.is_empty() && names.len() < FILES as usize,
        "{names:?}"
    );
    // Under their real names only, and each one whole.
    for name in names {
        let was = fs::read(source.join(&name)).unwrap();
        assert!(fs::read(restored.join(&name)).unwrap() == was, "{name:?}");
    }

    fs::remove_file(filler).unwrap();
    let command = server.order_restore(snapshot, request()).await;
    let answer = server.answer(command).await;
    assert!(
        matches!(answer, CommandResult::Restored { failed: 0, .. }),
        "{answer:?}"
    );
    let things = |folder: &Path| {
        let mut things = BTreeMap::new();
        on_disk(folder, "", &mut things);
        things
    };
    assert!(things(&restored) == things(&source));
    agent.stop().await.unwrap();
    server.stop().await;
    let _ = fs::remove_dir_all(&disk);
}

/// The same for an image that is written back into a file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a small file system: tools/hardening/run.sh"]
async fn an_image_written_onto_a_full_disk_keeps_the_file_that_was_there() {
    let disk = small("HB_SMALL_TARGET", "image");
    let dir = TempDir::new("full-image");
    let source = dir.path().join("volume.img");
    write(&source, &noise(6_000_000, 3));
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.image_job(&dir.protocol("volume.img")).await;
    let snapshot = server.back_up(job).await;

    let target = disk.join("volume.img");
    // An image only goes into a file that is at least as large.
    let before = noise(6_000_000, 4);
    write(&target, &before);
    let filler = fill(&disk, 2 * MB);
    let command = server
        .order_image_restore(snapshot, target.to_str().unwrap(), true)
        .await;
    let CommandResult::Failed {
        message,
        reason: why,
        ..
    } = server.answer(command).await
    else {
        panic!("an image was written onto a full disk");
    };
    assert!(fs::read(&target).unwrap() == before, "{message}");
    assert_eq!(left_over(&disk, ".tmp"), Vec::<PathBuf>::new());

    fs::remove_file(filler).unwrap();
    let command = server
        .order_image_restore(snapshot, target.to_str().unwrap(), true)
        .await;
    let answer = server.answer(command).await;
    assert!(
        fs::read(&target).unwrap() == noise(6_000_000, 3),
        "{answer:?}"
    );
    agent.stop().await.unwrap();
    server.stop().await;
    let _ = fs::remove_dir_all(&disk);
    // Last, so that the files are checked whatever the words are.
    let code = why.map(|reason| reason.code);
    assert_eq!(code.as_deref(), Some(reason::DISK_FULL), "{message}");
}
