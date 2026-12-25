//! Backups of what does not stay put: a file system that gives its files other numbers on every
//! look (a USB stick with FAT or exFAT, sshfs), and a file that is replaced between being looked at
//! and being opened. Each backup is brought back and compared with the disk.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_agent::testing::Hooks;
#[cfg(unix)]
use hangar_backup_agent::testing::Numbers;
use hangar_backup_protocol::admin::{RestoreRequest, Run};
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::{BackupKind, RunState, Warning};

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
    async fn new(test: &str, make: impl Fn(&Path)) -> Self {
        let dir = TempDir::new(test);
        make(&dir.path().join("source"));
        let server = Server::start(dir.path(), "127.0.0.1:0").await;
        server.connect(dir.path()).await;
        let agent = Agent::start(settings(&dir.path().join("agent")));
        let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
        tokio::time::sleep(SETTLE).await;
        Self {
            dir,
            server,
            agent,
            job,
        }
    }

    fn source(&self) -> std::path::PathBuf {
        self.dir.path().join("source")
    }

    async fn run(&self, kind: BackupKind) -> Run {
        let run = self.server.back_up_kind(self.job, kind).await;
        assert!(run.state.has_snapshot(), "{:?}", run.state);
        run
    }

    async fn warnings(&self, run: &Run) -> Vec<Warning> {
        self.server.app.store.report(run.id).await.unwrap().warnings
    }

    /// What the disk holds, named as the snapshot names it.
    fn on_disk(&self) -> Things {
        let mut things = Things::new();
        on_disk(&self.source(), &self.dir.protocol("source"), &mut things);
        things
    }

    /// The snapshot must hold what the disk holds, and the agent must restore the same.
    #[cfg_attr(not(unix), allow(dead_code))]
    async fn assert_restores(&self, run: &Run, expected: &Things) {
        self.assert_restores_by(run, expected, |things| things)
            .await;
    }

    /// As [`Self::assert_restores`], with `loose` applied to everything compared: replacing a file
    /// changes the time of its folder after the folder was backed up, which is right.
    async fn assert_restores_by(&self, run: &Run, expected: &Things, loose: fn(Things) -> Things) {
        let expected = &loose(clone(expected));
        let backed_up = loose(self.server.read_back(run.id).await);
        for (name, thing) in expected {
            assert!(
                backed_up.get(name) == Some(thing),
                "{name:?}: {:?} against {thing:?}",
                backed_up.get(name)
            );
        }
        assert_eq!(backed_up.len(), expected.len(), "names differ");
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
        let source = self.dir.protocol("source").replacen(':', "", 1);
        let below = self.dir.path().join(&target);
        let mut restored = Things::new();
        on_disk(
            &below.join(source.trim_start_matches('/')),
            "",
            &mut restored,
        );
        let mut original = Things::new();
        on_disk(&self.source(), "", &mut original);
        assert!(
            loose(restored) == loose(original),
            "the restore differs from the disk"
        );
    }

    async fn end(self) {
        self.agent.stop().await.unwrap();
        self.server.stop().await;
    }
}

fn clone(things: &Things) -> Things {
    let copy = |thing: &Thing| Thing {
        content: thing.content.clone(),
        modified_ns: thing.modified_ns,
        mode: thing.mode,
    };
    things.iter().map(|(n, t)| (n.clone(), copy(t))).collect()
}

/// Folders without their times.
fn without_folder_times(mut things: Things) -> Things {
    for thing in things.values_mut().filter(|t| t.content.is_none()) {
        thing.modified_ns = 0;
    }
    things
}

/// Replaces `path` by another file of the same name, as editors and package managers do.
fn replace(path: &Path, content: &[u8]) {
    let other = path.with_extension("new");
    fs::write(&other, content).unwrap();
    fs::rename(&other, path).unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn numbers_that_change_with_every_look_neither_lose_nor_repeat_a_file() {
    let hooks = Hooks::take();
    hooks.numbers(Numbers::ChangingAndKnown);
    let setup = Setup::new("numbers-known", make_tree).await;
    let full = setup.run(BackupKind::Incremental).await;
    assert_eq!(full.kind, BackupKind::Full);
    assert_eq!(setup.warnings(&full).await, Vec::new());
    setup.assert_restores(&full, &setup.on_disk()).await;

    // Nothing changed: nothing is read, although every number is another one.
    let idle = setup.run(BackupKind::Incremental).await;
    assert_eq!(
        (idle.kind, idle.state),
        (BackupKind::Incremental, RunState::Succeeded)
    );
    assert_eq!((idle.stats.files_read, idle.stats.bytes_uploaded), (0, 0));
    assert_eq!(setup.warnings(&idle).await, Vec::new());
    assert_eq!(
        (idle.stats.files, idle.stats.folders),
        (full.stats.files, full.stats.folders)
    );
    setup.assert_restores(&idle, &setup.on_disk()).await;

    // What did change is read, and only that.
    write(&setup.source().join("many/7.txt"), b"longer than before");
    write(&setup.source().join("new.txt"), b"new");
    let changed = setup.run(BackupKind::Incremental).await;
    assert_eq!(setup.warnings(&changed).await, Vec::new());
    assert_eq!(changed.stats.files_read, 2);
    setup.assert_restores(&changed, &setup.on_disk()).await;
    setup.end().await;
}

/// A file system is asked about once per device and path of the job, not once per file. The count
/// ahead of a first backup is a walk of its own and asks for itself.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_file_system_is_asked_once_and_not_for_every_file() {
    let hooks = Hooks::take();
    let setup = Setup::new("numbers-asked", make_tree).await;
    // Without `O_PATH` the look at an entry asks once for itself.
    let times = if cfg!(target_os = "linux") { 1 } else { 2 };
    let first = setup.run(BackupKind::Full).await;
    assert_eq!(setup.warnings(&first).await, Vec::new());
    assert!(first.stats.files > 300);
    // The count ends with the backup, which may be before it asked.
    let asked = hooks.statfs_calls();
    assert!((times..=2 * times).contains(&asked), "asked {asked} times");

    // With an earlier backup nothing is counted ahead: what is asked now is the backup's own.
    for n in 0..300 {
        let path = setup.source().join(format!("many/{n}.txt"));
        write(&path, format!("file {n}, longer than before").as_bytes());
    }
    tokio::time::sleep(SETTLE).await;
    let before = hooks.statfs_calls();
    let second = setup.run(BackupKind::Incremental).await;
    assert_eq!(second.kind, BackupKind::Incremental);
    assert_eq!(setup.warnings(&second).await, Vec::new());
    assert_eq!(second.stats.files_read, 300);
    assert_eq!(hooks.statfs_calls() - before, times);
    setup.end().await;
}

/// The same numbers on a file system that does not say so: what the test would show if the agent
/// were not prepared for them. It keeps the first test honest.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_test_notices_numbers_that_change_unannounced() {
    let hooks = Hooks::take();
    hooks.numbers(Numbers::ChangingUnknown);
    let setup = Setup::new("numbers-unknown", |root| {
        write(&root.join("a/one.txt"), b"one");
        write(&root.join("two.txt"), b"two");
    })
    .await;
    // The path of the job looks lost, so the run does not count as a backup.
    let run = setup.server.back_up_kind(setup.job, BackupKind::Full).await;
    assert_ne!(run.state, RunState::Succeeded, "nothing was noticed");
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_replaced_before_it_is_opened_is_looked_at_again() {
    let hooks = Hooks::take();
    let setup = Setup::new("swap-once", make_tree).await;
    let path = setup.source().join("many/7.txt");
    let swapped = Arc::new(AtomicBool::new(false));
    let seen = swapped.clone();
    hooks.before_open(move |opened| {
        if opened.ends_with("many/7.txt") && !seen.swap(true, Ordering::SeqCst) {
            replace(
                opened,
                b"the file that is there when it is opened, and longer",
            );
        }
    });
    let run = setup.run(BackupKind::Full).await;
    assert!(swapped.load(Ordering::SeqCst), "the hook never ran");
    assert_eq!(setup.warnings(&run).await, Vec::new());
    assert_eq!(run.state, RunState::Succeeded);
    assert_eq!(
        fs::read(&path).unwrap(),
        b"the file that is there when it is opened, and longer"
    );
    // Content, size and time of the new file, not those of the one that was looked at.
    setup
        .assert_restores_by(&run, &setup.on_disk(), without_folder_times)
        .await;
    setup.end().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_is_replaced_again_and_again_is_a_warning_with_its_path() {
    let hooks = Hooks::take();
    let setup = Setup::new("swap-always", make_tree).await;
    let count = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = count.clone();
    hooks.before_open(move |opened| {
        if opened.ends_with("many/7.txt") {
            let n = counted.fetch_add(1, Ordering::SeqCst);
            replace(opened, format!("version {n}").as_bytes());
        }
    });
    let run = setup.run(BackupKind::Full).await;
    // One look, one more, and no third.
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let warnings = setup.warnings(&run).await;
    let path = format!("{}/many/7.txt", setup.dir.protocol("source"));
    assert_eq!(
        warnings,
        vec![Warning {
            path,
            message: "Replaced by something else while it was opened.".to_owned(),
            reason: Some(hangar_backup_protocol::Reason {
                code: "link_not_followed".into(),
                detail: None
            }),
        }]
    );
    // Everything else is complete; the file itself is not in the snapshot.
    let mut expected = setup.on_disk();
    let name = format!("{}/many/7.txt", setup.dir.protocol("source"));
    assert!(expected.remove(&name).is_some());
    let backed_up = without_folder_times(setup.server.read_back(run.id).await);
    assert!(
        backed_up == without_folder_times(expected),
        "the rest differs from the disk"
    );
    setup.end().await;
}
