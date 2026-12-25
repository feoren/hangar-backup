//! Restores onto systems that behave as no test machine does: a file system that cannot give a file
//! its name without taking the place of what is there, a name that is taken in the last moment, and
//! threads that cannot be started. Every test takes the hooks, which are shared by the process.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hangar_backup_agent::testing::Hooks;
use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::Warning;

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

/// More than are on the way at once.
const FILES: usize = 40;

type Things = BTreeMap<String, Thing>;

struct Setup {
    dir: TempDir,
    server: Server,
    /// `None` only while a test has stopped it.
    agent: Option<Agent>,
    snapshot: i64,
}

fn name(number: usize) -> String {
    format!("{number:03}.txt")
}

impl Setup {
    async fn new(test: &str) -> Self {
        Self::of(test, FILES).await
    }

    async fn of(test: &str, files: usize) -> Self {
        let dir = TempDir::new(test);
        let source = dir.path().join("source");
        fs::create_dir_all(&source).unwrap();
        #[cfg(windows)]
        support::close_to_others(&source);
        for n in 0..files {
            write(&source.join(name(n)), format!("file {n}").as_bytes());
        }
        let server = Server::start(dir.path(), "127.0.0.1:0").await;
        server.connect(dir.path()).await;
        let agent = Agent::start(settings(&dir.path().join("agent")));
        let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
        let snapshot = server.back_up(job).await;
        Self {
            dir,
            server,
            agent: Some(agent),
            snapshot,
        }
    }

    /// Where the files come back, below the folder `target` of the test.
    fn restored(&self) -> PathBuf {
        let source = self.dir.protocol("source").replacen(':', "", 1);
        self.dir
            .path()
            .join("target")
            .join(source.trim_start_matches('/'))
    }

    fn request(&self, existing: Existing) -> RestoreRequest {
        RestoreRequest {
            device_id: None,
            paths: Vec::new(),
            target: RestoreTarget::Folder {
                path: self.dir.protocol("target"),
            },
            existing,
            copy_label: Some("copy".to_owned()),
            offset_minutes: 0,
        }
    }

    /// Orders a restore of many files and returns once a good part of them is there.
    async fn under_way(&self) -> i64 {
        let request = self.request(Existing::Keep);
        let command = self.server.order_restore(self.snapshot, request).await;
        while !self.restored().join(name(50)).exists() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        command
    }

    /// The names of the restore itself that are in the folder.
    fn own_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.names().into_iter().collect();
        names.retain(|name| name.starts_with(".hangar-backup"));
        names
    }

    fn time(folder: &Path) -> std::time::SystemTime {
        fs::metadata(folder).unwrap().modified().unwrap()
    }

    /// The restored files, the failed ones and the warnings.
    async fn restore(&self, existing: Existing) -> (u64, u64, Vec<Warning>) {
        let command = self
            .server
            .order_restore(self.snapshot, self.request(existing))
            .await;
        match self.server.answer(command).await {
            CommandResult::Restored {
                files,
                failed,
                warnings,
                ..
            } => (files, failed, warnings),
            other => panic!("{other:?}"),
        }
    }

    fn things(folder: &Path) -> Things {
        let mut things = BTreeMap::new();
        on_disk(folder, "", &mut things);
        things
    }

    fn assert_complete(&self) {
        let before = Self::things(&self.dir.path().join("source"));
        let after = Self::things(&self.restored());
        assert_eq!(
            after.keys().collect::<Vec<_>>(),
            before.keys().collect::<Vec<_>>()
        );
        for (name, thing) in &before {
            assert!(after[name] == *thing, "{name:?} came back differently");
        }
    }

    fn names(&self) -> BTreeSet<String> {
        fs::read_dir(self.restored())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    async fn end(self) {
        self.agent.unwrap().stop().await.unwrap();
        self.server.stop().await;
    }
}

/// What a file system says that can neither rename without replacing nor make a hard link.
fn cannot() -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overwriting_needs_no_way_to_place_without_replacing() {
    let hooks = Hooks::take();
    let setup = Setup::new("placing-cannot-overwrite").await;
    hooks.before_place(|_| cannot());
    let (files, failed, warnings) = setup.restore(Existing::Overwrite).await;
    assert_eq!((files, failed), (FILES as u64, 0), "{warnings:?}");
    setup.assert_complete();
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keeping_replaces_nothing_where_placing_is_not_possible() {
    let hooks = Hooks::take();
    let setup = Setup::new("placing-cannot-keep").await;
    hooks.before_place(|_| cannot());
    let (files, failed, warnings) = setup.restore(Existing::Keep).await;
    assert_eq!((files, failed), (0, FILES as u64), "{warnings:?}");
    assert_eq!(setup.names(), BTreeSet::new());
    setup.end().await;
}

/// Somebody else writes the file `007` right before the restore gives it its name.
fn taken_late(folder: PathBuf) -> impl FnMut(&str) -> io::Result<()> + Send {
    let mut taken = false;
    move |placed| {
        if placed == name(7) && !std::mem::replace(&mut taken, true) {
            fs::write(folder.join(placed), "somebody else's").unwrap();
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_taken_in_the_last_moment_is_overwritten_when_asked_for() {
    let hooks = Hooks::take();
    let setup = Setup::new("placing-late-overwrite").await;
    hooks.before_place(taken_late(setup.restored()));
    let (files, failed, warnings) = setup.restore(Existing::Overwrite).await;
    assert_eq!((files, failed), (FILES as u64, 0), "{warnings:?}");
    setup.assert_complete();
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_taken_in_the_last_moment_is_kept() {
    let hooks = Hooks::take();
    let setup = Setup::new("placing-late-keep").await;
    hooks.before_place(taken_late(setup.restored()));
    let (files, failed, warnings) = setup.restore(Existing::Keep).await;
    assert_eq!((files, failed), (FILES as u64 - 1, 1), "{warnings:?}");
    let there = fs::read_to_string(setup.restored().join(name(7))).unwrap();
    assert_eq!(there, "somebody else's");
    assert_eq!(setup.names(), (0..FILES).map(name).collect());
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fewer_threads_than_wished_restore_everything() {
    let hooks = Hooks::take();
    let setup = Setup::new("placing-threads").await;
    for allowed in [0, 1, 3] {
        hooks.restore_threads(allowed);
        let (files, failed, warnings) = setup.restore(Existing::Overwrite).await;
        assert_eq!(
            (files, failed),
            (FILES as u64, 0),
            "{allowed}: {warnings:?}"
        );
        setup.assert_complete();
        fs::remove_dir_all(setup.dir.path().join("target")).unwrap();
    }
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_thread_that_ends_leaves_nothing_half_written() {
    let hooks = Hooks::take();
    let setup = Setup::new("placing-panic").await;
    hooks.before_place(|placed| {
        assert_ne!(placed, name(7), "the thread ends here");
        Ok(())
    });
    let (files, failed, warnings) = setup.restore(Existing::Keep).await;
    assert_eq!((files, failed), (FILES as u64 - 1, 1), "{warnings:?}");
    let others = (0..FILES).filter(|n| *n != 7).map(name).collect();
    assert_eq!(setup.names(), others);
    setup.end().await;
}

/// Enough files that a restore of them can be caught in the middle.
const MANY: usize = 400;

/// Each file takes this long to get its name, one after the other.
fn slowly(_: &str) -> io::Result<()> {
    std::thread::sleep(Duration::from_millis(5));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_small_files_go_on_after_the_agent_was_stopped() {
    let hooks = Hooks::take();
    let mut setup = Setup::of("placing-stopped", MANY).await;
    hooks.before_place(slowly);
    let command = setup.under_way().await;
    setup.agent.take().unwrap().stop().await.unwrap();
    let status = setup.server.app.commands.status(command).await.unwrap();
    assert!(status.result.is_none(), "stopped too late to say anything");
    let halfway = setup.own_names();
    assert_eq!(halfway, [".hangar-backup-restore.new"], "only the marker");
    let settings = settings(&setup.dir.path().join("agent"));
    setup.agent = Some(Agent::start(settings));
    let CommandResult::Restored {
        files,
        kept,
        failed,
        ..
    } = setup.server.answer(command).await
    else {
        panic!("not restored");
    };
    assert_eq!((files + kept, failed), (MANY as u64, 0));
    assert!(files > 0 && kept > 0, "{files} {kept}");
    setup.assert_complete();
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_withdrawn_restore_of_many_small_files_leaves_only_whole_ones() {
    let hooks = Hooks::take();
    let setup = Setup::of("placing-withdrawn", MANY).await;
    hooks.before_place(slowly);
    let command = setup.under_way().await;
    let commands = &setup.server.app.commands;
    commands.cancel(command, now_ms()).await.unwrap();
    // The next one only starts when that one is over.
    let mut other = setup.request(Existing::Keep);
    other.paths = vec![setup.dir.protocol(&format!("source/{}", name(0)))];
    other.target = RestoreTarget::Folder {
        path: setup.dir.protocol("other"),
    };
    let other = setup.server.order_restore(setup.snapshot, other).await;
    setup.server.answer(other).await;
    let result = commands.status(command).await.unwrap().result;
    assert!(matches!(result, Some(CommandResult::Cancelled)));
    assert_eq!(setup.own_names(), Vec::<String>::new());
    let names = setup.names();
    assert!(names.len() < MANY, "{}", names.len());
    for name in names {
        let restored = fs::read(setup.restored().join(&name)).unwrap();
        let source = setup.dir.path().join("source").join(&name);
        assert_eq!(restored, fs::read(source).unwrap(), "{name}");
    }
    let source = setup.dir.path().join("source");
    assert_eq!(Setup::time(&setup.restored()), Setup::time(&source));
    setup.end().await;
}
