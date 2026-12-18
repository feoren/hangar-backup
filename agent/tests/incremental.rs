//! Incremental and differential backups with the real server: each one restores completely, reads
//! only what it has to, and never hides that something is missing.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use hangar_backup_protocol::admin::{RestoreRequest, Run};
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::BackupKind::{Differential, Full, Incremental};
use hangar_backup_protocol::{BackupKind, Method, RunState, Warning};

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

type Things = BTreeMap<String, Thing>;

/// Longer than the agent waits until it trusts the time of a file.
const SETTLE: Duration = Duration::from_millis(3500);

struct Setup {
    dir: TempDir,
    server: Server,
    agent: Agent,
    job: i64,
}

impl Setup {
    /// Backs up the folders `paths`, which `make` fills below the test's own.
    async fn new(test: &str, paths: &[&str], make: impl Fn(&Path)) -> Self {
        let dir = TempDir::new(test);
        make(dir.path());
        let server = Server::start(dir.path(), "127.0.0.1:0").await;
        server.connect(dir.path()).await;
        let agent = Agent::start(settings(&dir.path().join("agent")));
        let paths = paths.iter().map(|path| dir.protocol(path)).collect();
        let job = server.job(paths, Vec::new()).await;
        tokio::time::sleep(SETTLE).await;
        Self {
            dir,
            server,
            agent,
            job,
        }
    }

    /// Goes on with another job of the same folder, which makes differential backups.
    async fn differential(&mut self) {
        let paths = vec![self.dir.protocol("source")];
        let method = Method::Differential;
        self.job = self.server.job_of(method, paths, Vec::new()).await;
    }

    async fn run(&self, kind: BackupKind) -> Run {
        let run = self.server.back_up_kind(self.job, kind).await;
        assert!(run.state.has_snapshot(), "{:?}", run.state);
        run
    }

    async fn warnings(&self, run: &Run) -> Vec<Warning> {
        self.server.app.store.report(run.id).await.unwrap().warnings
    }

    fn things(&self, folder: &Path) -> Things {
        let mut things = BTreeMap::new();
        on_disk(folder, "", &mut things);
        things
    }

    /// What comes back from a snapshot of the folder `source` in a new folder.
    async fn restored(&self, run: &Run) -> Things {
        self.restored_folder(run, "source").await
    }

    async fn restored_folder(&self, run: &Run, folder: &str) -> Things {
        let target = format!("restored {}", run.id);
        let request = RestoreRequest {
            device_id: None,
            paths: Vec::new(),
            target: RestoreTarget::Folder {
                path: self.dir.protocol(&target),
            },
            existing: Existing::Keep,
            copy_label: None,
            offset_minutes: 0,
        };
        let command = self.server.order_restore(run.id, request).await;
        match self.server.answer(command).await {
            CommandResult::Restored {
                failed: 0, kept: 0, ..
            } => {}
            other => panic!("{other:?}"),
        }
        let source = self.dir.protocol(folder).replacen(':', "", 1);
        let below = self.dir.path().join(target);
        self.things(&below.join(source.trim_start_matches('/')))
    }

    async fn end(self) {
        self.agent.stop().await.unwrap();
        self.server.stop().await;
    }
}

fn assert_same(things: &Things, expected: &Things) {
    let names = |things: &Things| things.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(things), names(expected));
    for (name, thing) in expected {
        assert!(things[name] == *thing, "{name:?} came back differently");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_kind_brings_back_everything_and_reads_only_what_changed() {
    let mut setup = Setup::new("kinds", &["source"], |root| make_tree(&root.join("source"))).await;
    let source = setup.dir.path().join("source");
    // Nothing to compare with yet.
    let full = setup.run(Incremental).await;
    assert_eq!(full.kind, Full);
    let links = if cfg!(unix) { 2 } else { 0 };
    assert_eq!(full.stats.files_read + links, full.stats.files);
    let at_first = setup.things(&source);

    let idle = setup.run(Incremental).await;
    assert_eq!((idle.kind, idle.state), (Incremental, RunState::Succeeded));
    assert_eq!((idle.stats.files_read, idle.stats.bytes_uploaded), (0, 0));
    assert_eq!(
        (idle.stats.files, idle.stats.folders, idle.stats.bytes),
        (full.stats.files, full.stats.folders, full.stats.bytes)
    );
    assert_same(&setup.restored(&idle).await, &at_first);

    // Another content of the same length, with its old time back.
    let sly = source.join("a.txt");
    let old = fs::metadata(&sly).unwrap().modified().unwrap();
    write(&sly, b"ORDER");
    let file = fs::File::options().write(true).open(&sly).unwrap();
    file.set_modified(old).unwrap();
    drop(file);
    write(&source.join("many/7.txt"), b"longer than before");
    fs::remove_file(source.join("many/8.txt")).unwrap();
    fs::rename(source.join("many/9.txt"), source.join("many/9 moved.txt")).unwrap();
    fs::remove_dir_all(source.join("a b")).unwrap();
    fs::remove_file(source.join("one chunk")).unwrap();
    write(&source.join("one chunk/is a folder now"), b"new");
    let later = setup.things(&source);

    let changed = setup.run(Incremental).await;
    assert_eq!(changed.state, RunState::Succeeded);
    assert_eq!(changed.stats.files_read, 4);
    assert_same(&setup.restored(&changed).await, &later);

    // It read the four too soon after their change to trust their times. The next one settles that,
    // however long this test takes: only the run right after the change decides it.
    tokio::time::sleep(SETTLE).await;
    assert_eq!(setup.run(Incremental).await.stats.files_read, 4, "settled");
    assert_eq!(setup.run(Incremental).await.stats.files_read, 0);
    let again = setup.run(Full).await;
    assert_eq!(again.stats.files_read + links, again.stats.files);
    assert_same(&setup.restored(&again).await, &later);

    // Everything that changed since the full one, however often it was backed up since.
    setup.differential().await;
    setup.run(Full).await;
    write(&source.join("many/7.txt"), b"and once more");
    write(&source.join("many/5.txt"), b"this one too");
    let latest = setup.things(&source);
    for _ in 0..2 {
        tokio::time::sleep(SETTLE).await;
        let since_full = setup.run(Differential).await;
        assert_eq!(since_full.kind, Differential);
        assert_eq!(since_full.stats.files_read, 2);
        assert_same(&setup.restored(&since_full).await, &latest);
    }
    // None of it touched the first one.
    assert_same(&setup.restored(&full).await, &at_first);
    setup.end().await;
}

/// The server lost a piece. The file is still there, so the next backup of any kind gets it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_chunk_is_sent_again_by_an_incremental_backup() {
    let setup = Setup::new("lost-chunk", &["source"], |root| {
        write(&root.join("source/large"), &noise(9_000_000, 5));
        write(&root.join("source/small"), b"small");
    })
    .await;
    let full = setup.run(Full).await;
    let chunks = chunk_files(setup.dir.path());
    let largest = chunks
        .iter()
        .max_by_key(|file| file.metadata().unwrap().len());
    fs::remove_file(largest.unwrap()).unwrap();
    let next = setup.run(Incremental).await;
    assert_eq!((next.kind, next.state), (Incremental, RunState::Succeeded));
    assert_eq!(next.stats.files_read, 1);
    assert!(next.stats.bytes_uploaded > 0 && next.stats.bytes_uploaded < 9_000_000);
    let expected = setup.things(&setup.dir.path().join("source"));
    assert_same(&setup.restored(&next).await, &expected);
    assert_same(&setup.restored(&full).await, &expected);
    setup.end().await;
}

/// Keeps others from reading a file. `None` where nobody can be kept from it, as for root.
fn lock(path: &Path) -> Option<impl Drop> {
    #[allow(dead_code)] // Windows only needs the open file, Unix only the path.
    struct Unlock(fs::File, std::path::PathBuf);
    impl Drop for Unlock {
        fn drop(&mut self) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&self.1, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
    }
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::File::options().read(true).share_mode(0).open(path)
    };
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::PermissionsExt;
        let file = fs::File::open(path);
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        file
    };
    let lock = Unlock(file.unwrap(), path.to_owned());
    fs::File::open(path).is_err().then_some(lock)
}

/// An older version in its place would look like the current one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_file_nobody_can_read_is_missing_and_said_so() {
    let setup = Setup::new("unreadable", &["source"], |root| {
        for name in ["busy", "free", "idle"] {
            write(&root.join("source").join(name), b"first");
        }
    })
    .await;
    let source = setup.dir.path().join("source");
    setup.run(Full).await;
    let busy = source.join("busy");
    write(&busy, b"second");
    let Some(locked) = lock(&busy) else {
        return setup.end().await;
    };
    let run = setup.run(Incremental).await;
    // On Windows the lock keeps out only those who cannot make a shadow copy: an administrator,
    // as on the CI runner, reads the new content from one (`tests/shadow.rs`).
    #[cfg(windows)]
    if run.state == RunState::Succeeded {
        let back = setup.restored(&run).await;
        let busy = back.get("/busy").expect("the locked file is in the backup");
        assert_eq!(busy.content.as_deref(), Some(&b"second"[..]));
        drop(locked);
        return setup.end().await;
    }
    assert_eq!(run.state, RunState::Warnings);
    assert_eq!(run.stats.files_skipped, 1);
    let warnings = setup.warnings(&run).await;
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].path, setup.dir.protocol("source/busy"));
    let back = setup.restored(&run).await;
    let names: Vec<_> = back.keys().map(String::as_str).collect();
    assert_eq!(names, ["", "/free", "/idle"]);
    drop(locked);

    // Nothing about the file itself has to change for it to come back.
    let run = setup.run(Incremental).await;
    assert_eq!(run.state, RunState::Succeeded);
    assert_same(&setup.restored(&run).await, &setup.things(&source));
    setup.end().await;
}

/// The backup was there already, so nobody has to read the file again to have it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unchanged_file_in_use_by_another_program_is_taken_over() {
    let setup = Setup::new("in-use", &["source"], |root| {
        write(&root.join("source/busy"), b"first");
    })
    .await;
    setup.run(Full).await;
    let locked = lock(&setup.dir.path().join("source/busy")).unwrap();
    let run = setup.run(Incremental).await;
    assert_eq!(run.state, RunState::Succeeded);
    assert_eq!((run.stats.files, run.stats.files_read), (1, 0));
    drop(locked);
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drive_that_was_away_is_complete_again_afterwards() {
    let setup = Setup::new("away", &["drive", "source"], |root| {
        write(&root.join("drive/photos/1"), b"one");
        write(&root.join("drive/photos/2"), b"two");
        write(&root.join("source/file"), b"here");
    })
    .await;
    let (drive, away) = (
        setup.dir.path().join("drive"),
        setup.dir.path().join("away"),
    );
    let photos = setup.dir.protocol("drive/photos/1");
    let full = setup.run(Full).await;
    let before = setup.server.read_back(full.id).await;

    fs::rename(&drive, &away).unwrap();
    let without = setup.run(Incremental).await;
    assert_eq!(without.state, RunState::Warnings);
    let listed = setup.server.read_back(without.id).await;
    assert!(!listed.contains_key(&photos), "not there, so not backed up");
    fs::rename(&away, &drive).unwrap();

    // Its files have not changed since the full one, but the last one lacks them.
    let back = setup.run(Incremental).await;
    assert_eq!(back.state, RunState::Succeeded);
    assert_eq!(back.stats.files_read, 2);
    assert_eq!(back.stats.bytes_uploaded, 0);
    assert!(setup.server.read_back(back.id).await == before);
    let restored = setup.restored_folder(&back, "drive").await;
    assert_same(&restored, &setup.things(&drive));
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_broke_off_is_gone_on_with() {
    let mut setup = Setup::new("go-on", &["source"], |root| {
        for n in 0..2_200 {
            let path = root.join(format!("source/a/{n}"));
            write(&path, n.to_string().as_bytes());
        }
        for n in 0..12 {
            write(
                &root.join(format!("source/b/{n}")),
                &noise(5_000_000, n + 1),
            );
        }
    })
    .await;
    let root = setup.dir.path().to_owned();
    let address = setup.server.address.to_string();
    setup.server.order(setup.job).await;
    // The first page of the file list is there, and something of what comes after it.
    let listed = || {
        let pages = fs::read_dir(root.join("server/data/pages")).unwrap();
        pages
            .flat_map(|folder| fs::read_dir(folder.unwrap().path()).unwrap())
            .count()
    };
    while listed() == 0 {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    setup.server.stop().await;

    setup.server = Server::start(&root, &address).await;
    let second = setup.server.ended(2).await;
    assert_eq!((second.kind, second.state), (Full, RunState::Succeeded));
    assert_eq!(second.stats.files, 2_212);
    assert!(
        second.stats.files_read <= 2_212 - 1_900,
        "{} read",
        second.stats.files_read
    );
    let expected = setup.things(&root.join("source"));
    assert_same(&setup.restored(&second).await, &expected);
    setup.end().await;
}
