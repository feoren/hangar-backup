//! A USB stick with FAT and a drive over sshfs, both mounted for real: full and incremental
//! backups through changes, renames, deletions and a new mount, each compared with what lies there.
//! `tools/hardening/run.sh` mounts the drives and runs these.

#![cfg(target_os = "linux")]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::{BackupKind, RunState};
use support::real::*;
use support::{settings, Agent, TempDir};

/// Longer than the agent waits until it trusts the time of a file.
const SETTLE: Duration = Duration::from_millis(4500);

struct Drive {
    mount: PathBuf,
    /// Unmounts and mounts again, run by the shell.
    remount: String,
}

impl Drive {
    fn from(name: &str) -> Self {
        let get = |variable: String| {
            std::env::var(&variable)
                .unwrap_or_else(|_| panic!("{variable} is not set: run tools/hardening"))
        };
        Self {
            mount: get(format!("HB_{name}")).into(),
            remount: get(format!("HB_{name}_REMOUNT")),
        }
    }

    fn remount(&self) {
        let status = std::process::Command::new("sh")
            .args(["-c", &self.remount])
            .status()
            .unwrap();
        assert!(status.success(), "{}", self.remount);
    }
}

/// Contents and times of the files, by path.
fn files(things: BTreeMap<String, Thing>) -> BTreeMap<String, (Vec<u8>, i64)> {
    let files = things.into_iter();
    files
        .filter_map(|(path, thing)| Some((path, (thing.content?, thing.modified_ns))))
        .collect()
}

/// Changes a file and gives it its old time of modification back.
fn keeping_its_time(path: &Path, content: &[u8]) {
    let before = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, content).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(before).unwrap();
}

struct Setup {
    server: Server,
    dir: TempDir,
    source: PathBuf,
    name: String,
    job: i64,
    /// Where the snapshot differed from the drive.
    wrong: Vec<String>,
}

impl Setup {
    async fn back_up(&mut self, step: &str, kind: BackupKind) {
        tokio::time::sleep(SETTLE).await;
        let begin = Instant::now();
        let run = self.server.back_up_kind(self.job, kind).await;
        let seconds = begin.elapsed().as_secs_f64();
        let warnings = self.server.app.store.report(run.id).await.unwrap().warnings;
        assert_eq!(run.state, RunState::Succeeded, "{step}: {warnings:?}");
        eprintln!(
            "MEASURED {step}: {kind:?}, {} files, {} read, {} of {} bytes uploaded, {seconds:.1} s",
            run.stats.files, run.stats.files_read, run.stats.bytes_uploaded, run.stats.bytes,
        );
        let mut there = BTreeMap::new();
        on_disk(&self.source, &self.name, &mut there);
        let there = files(there);
        let held = files(self.server.read_back(run.id).await);
        if held != there {
            let differs: Vec<_> = there
                .keys()
                .chain(held.keys())
                .filter(|path| held.get(*path) != there.get(*path))
                .map(|path| path.rsplit('/').next().unwrap_or_default().to_owned())
                .collect();
            self.wrong.push(format!("{step}: {differs:?}"));
        }
    }
}

async fn through_every_change(variable: &str) {
    let drive = Drive::from(variable);
    let source = drive.mount.join("source");
    let _ = fs::remove_dir_all(&source);
    let _ = fs::remove_dir_all(drive.mount.join("restored"));
    for n in 0..500 {
        write(
            &source.join(format!("many/{n:03}.txt")),
            format!("file {n}").as_bytes(),
        );
    }
    write(&source.join("big.bin"), &noise(8_000_000, 1));
    write(&source.join("Ä ö ß 漢字.txt"), b"names");
    write(&source.join("edited.txt"), b"first");
    write(&source.join("gone.txt"), b"goes");
    write(&source.join("old name.txt"), b"moves");
    write(&source.join("vault.bin"), &noise(300_000, 2));
    write(&source.join("swap-1.bin"), &noise(100_000, 3));
    write(&source.join("swap-2.bin"), &noise(100_000, 4));
    let time = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    for name in ["swap-1.bin", "swap-2.bin"] {
        let file = fs::File::options().write(true).open(source.join(name));
        file.unwrap().set_modified(time).unwrap();
    }

    let dir = TempDir::new(&format!("removable-{variable}"));
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let name = source.to_str().unwrap().to_owned();
    let job = server.job(vec![name.clone()], Vec::new()).await;
    let mut setup = Setup {
        server,
        dir,
        source: source.clone(),
        name: name.clone(),
        job,
        wrong: Vec::new(),
    };

    setup.back_up("first", BackupKind::Full).await;
    setup
        .back_up("nothing changed", BackupKind::Incremental)
        .await;
    drive.remount();
    setup
        .back_up("mounted again", BackupKind::Incremental)
        .await;
    setup.back_up("once more", BackupKind::Incremental).await;

    write(&source.join("edited.txt"), b"second, and longer");
    fs::remove_file(source.join("gone.txt")).unwrap();
    fs::rename(source.join("old name.txt"), source.join("new name.txt")).unwrap();
    fs::rename(source.join("many"), source.join("moved")).unwrap();
    write(&source.join("added.txt"), b"new");
    setup
        .back_up("edited, renamed, deleted", BackupKind::Incremental)
        .await;

    keeping_its_time(&source.join("vault.bin"), &noise(300_000, 5));
    setup
        .back_up("same size, time put back", BackupKind::Incremental)
        .await;

    keeping_its_time(&source.join("vault.bin"), &noise(300_000, 6));
    drive.remount();
    setup
        .back_up(
            "same size, time put back, mounted again",
            BackupKind::Incremental,
        )
        .await;

    fs::rename(source.join("swap-1.bin"), source.join("swap")).unwrap();
    fs::rename(source.join("swap-2.bin"), source.join("swap-1.bin")).unwrap();
    fs::rename(source.join("swap"), source.join("swap-2.bin")).unwrap();
    drive.remount();
    setup
        .back_up("two names swapped, mounted again", BackupKind::Incremental)
        .await;
    setup.back_up("full at the end", BackupKind::Full).await;

    // And back onto the drive.
    let snapshot = setup
        .server
        .app
        .jobs
        .runs(Default::default())
        .await
        .unwrap()[0]
        .id;
    let request = RestoreRequest {
        device_id: None,
        paths: vec![name.clone()],
        target: RestoreTarget::Folder {
            path: drive.mount.join("restored").to_str().unwrap().into(),
        },
        existing: Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    let command = setup.server.order_restore(snapshot, request).await;
    let answer = setup.server.answer(command).await;
    let CommandResult::Restored {
        failed, warnings, ..
    } = answer
    else {
        panic!("{answer:?}");
    };
    assert_eq!(failed, 0, "{warnings:?}");
    drive.remount();
    let restored = drive
        .mount
        .join("restored")
        .join(name.trim_start_matches('/'));
    let (mut was, mut is) = (BTreeMap::new(), BTreeMap::new());
    on_disk(&source, "s", &mut was);
    on_disk(&restored, "s", &mut is);
    assert!(files(was) == files(is), "restored onto the drive");

    let Setup {
        server, dir, wrong, ..
    } = setup;
    agent.stop().await.unwrap();
    server.stop().await;
    drop(dir);
    assert_eq!(wrong, Vec::<String>::new(), "taken for unchanged, or lost");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a mounted FAT drive: tools/hardening/run.sh"]
async fn a_usb_stick_with_fat() {
    through_every_change("USB").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a drive mounted with sshfs: tools/hardening/run.sh"]
async fn a_drive_over_sshfs() {
    through_every_change("SSHFS").await;
}
