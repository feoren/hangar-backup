//! Backed up by the agent, kept by the real server, restored by the agent, and compared with what
//! was there: contents, names, times and permissions.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::Warning;

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

type Things = BTreeMap<String, Thing>;

struct Setup {
    dir: TempDir,
    server: Server,
    agent: Agent,
    snapshot: i64,
}

#[derive(Debug)]
struct Restored {
    files: u64,
    kept: u64,
    failed: u64,
    warnings: Vec<Warning>,
}

impl Setup {
    /// Backs up the folder `source` that `make` fills.
    async fn new(test: &str, make: impl Fn(&Path)) -> Self {
        let dir = TempDir::new(test);
        let source = dir.path().join("source");
        fs::create_dir_all(&source).unwrap();
        make(&source);
        let server = Server::start(dir.path(), "127.0.0.1:0").await;
        server.connect(dir.path()).await;
        let agent = Agent::start(settings(&dir.path().join("agent")));
        let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
        let snapshot = server.back_up(job).await;
        Self {
            dir,
            server,
            agent,
            snapshot,
        }
    }

    fn request(&self, paths: &[&str], target: &str, existing: Existing) -> RestoreRequest {
        RestoreRequest {
            device_id: None,
            paths: paths.iter().map(|path| self.dir.protocol(path)).collect(),
            target: match target {
                "" => RestoreTarget::Original,
                folder => RestoreTarget::Folder {
                    path: self.dir.protocol(folder),
                },
            },
            existing,
        }
    }

    /// `target` is a folder of the test, or empty for the original place.
    async fn restore(&self, paths: &[&str], target: &str, existing: Existing) -> Restored {
        let request = self.request(paths, target, existing);
        let command = self.server.order_restore(self.snapshot, request).await;
        match self.server.answer(command).await {
            CommandResult::Restored {
                files,
                kept,
                failed,
                warnings,
                ..
            } => Restored {
                files,
                kept,
                failed,
                warnings,
            },
            other => panic!("{other:?}"),
        }
    }

    fn things(&self, folder: &str) -> Things {
        let mut things = BTreeMap::new();
        on_disk(&self.dir.path().join(folder), "", &mut things);
        things
    }

    /// Where a path of the test comes back below a folder.
    fn below(&self, folder: &str, path: &str) -> String {
        let path = self.dir.protocol(path).replacen(':', "", 1);
        format!("{folder}/{}", path.trim_start_matches('/'))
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
        assert!(
            things[name] == *thing,
            "{name:?} came back differently: {:?} {:?}, not {:?} {:?}",
            things[name].modified_ns,
            things[name].mode,
            thing.modified_ns,
            thing.mode
        );
    }
}

/// A time nothing else in a test has.
fn set_old(path: &Path) {
    let options = fs::File::options().write(true).open(path);
    let old = UNIX_EPOCH + Duration::new(1_100_000_000, 987_654_300);
    options.unwrap().set_modified(old).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everything_comes_back_in_another_folder() {
    let setup = Setup::new("restore-folder", |source| {
        make_tree(source);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Nobody could write into it any more, so this has to be its last step.
            let sealed = fs::Permissions::from_mode(0o555);
            fs::set_permissions(source.join("a b"), sealed).unwrap();
        }
    })
    .await;
    let before = setup.things("source");
    let restored = setup.restore(&[], "new/target", Existing::Keep).await;
    assert!(restored.warnings.is_empty(), "{:?}", restored.warnings);
    let below = setup.below("new/target", "source");
    assert_same(&setup.things(&below), &before);
    let folders = before.values().filter(|thing| thing.content.is_none());
    assert_eq!(restored.files as usize, before.len() - folders.count());
    assert_eq!((restored.kept, restored.failed), (0, 0));

    // All there already: nothing to do, and nothing changes.
    let again = setup.restore(&[], "new/target", Existing::Keep).await;
    assert_eq!((again.files, again.kept), (0, restored.files));
    assert_same(&setup.things(&below), &before);
    assert_same(&setup.things("source"), &before);
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_original_place_keeps_or_gives_way_as_chosen() {
    let setup = Setup::new("restore-original", make_tree).await;
    let before = setup.things("source");
    let source = setup.dir.path().join("source");
    let spoil = || {
        fs::remove_file(source.join("large.bin")).unwrap();
        fs::remove_dir_all(source.join("many")).unwrap();
        fs::write(source.join("a.txt"), b"changed since").unwrap();
        fs::write(source.join("added"), b"not in the backup").unwrap();
        set_old(&source.join("a/b/c/deep.txt"));
    };
    spoil();
    let mut protected = fs::metadata(source.join("a.txt")).unwrap().permissions();
    protected.set_readonly(true);
    fs::set_permissions(source.join("a.txt"), protected).unwrap();

    let restored = setup.restore(&[], "", Existing::Keep).await;
    assert_eq!((restored.files, restored.failed), (301, 0), "{restored:?}");
    let after = setup.things("source");
    assert_eq!(after["/large.bin"], before["/large.bin"]);
    assert_eq!(after["/many"], before["/many"]);
    let changed = Some(b"changed since".to_vec());
    assert_eq!(after["/a.txt"].content, changed);

    let restored = setup.restore(&[], "", Existing::Overwrite).await;
    assert!(restored.warnings.is_empty(), "{:?}", restored.warnings);
    let mut after = setup.things("source");
    assert!(
        after.remove("/added").is_some(),
        "it was nobody's to delete"
    );
    assert_same(&after, &before);
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_files_and_folders_leave_everything_else_alone() {
    let setup = Setup::new("restore-single", make_tree).await;
    let before = setup.things("source");
    let source = setup.dir.path().join("source");
    fs::write(source.join("a.txt"), b"changed").unwrap();
    fs::remove_dir_all(source.join("a/b")).unwrap();
    fs::write(source.join("a/new"), b"x").unwrap();
    let changed = setup.things("source");
    let paths = ["source/a/b/c", "source/nowhere"];
    let restored = setup.restore(&paths, "", Existing::Overwrite).await;
    assert_eq!((restored.files, restored.failed), (1, 1));
    assert_eq!(restored.warnings.len(), 1, "{:?}", restored.warnings);
    assert_eq!(
        restored.warnings[0].path,
        setup.dir.protocol("source/nowhere")
    );
    let after = setup.things("source");
    for path in ["/a/b", "/a/b/c", "/a/b/c/deep.txt"] {
        assert_eq!(after[path], before[path], "{path}");
    }
    assert_eq!(after["/a.txt"], changed["/a.txt"]);

    let paths = ["source/a.txt"];
    let restored = setup.restore(&paths, "one", Existing::Keep).await;
    assert_eq!((restored.files, restored.failed), (1, 0));
    let things = setup.things(&setup.below("one", "source"));
    assert_eq!(things.keys().collect::<Vec<_>>(), ["", "/a.txt"]);
    assert_eq!(things["/a.txt"], before["/a.txt"]);
    assert_eq!(things[""], before[""], "the folder on the way");
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_file_is_named_and_the_others_come_back() {
    let setup = Setup::new("restore-damaged", |source| {
        write(&source.join("a"), b"small before");
        write(&source.join("large"), &noise(9_000_000, 3));
        write(&source.join("z"), b"small after");
    })
    .await;
    let before = setup.things("source");
    let largest = chunk_files(setup.dir.path())
        .into_iter()
        .max_by_key(|file| file.metadata().unwrap().len());
    fs::remove_file(largest.unwrap()).unwrap();
    let restored = setup.restore(&[], "new", Existing::Keep).await;
    assert_eq!((restored.files, restored.failed), (2, 1));
    assert_eq!(restored.warnings.len(), 1);
    assert_eq!(
        restored.warnings[0].path,
        setup.dir.protocol("source/large")
    );
    assert!(restored.warnings[0].message.contains("damaged"));
    let mut expected = before;
    expected.remove("/large");
    // Nothing half of it either.
    assert_same(&setup.things(&setup.below("new", "source")), &expected);
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_stands_in_the_way_is_never_deleted() {
    let setup = Setup::new("restore-blocked", |source| {
        write(&source.join("file"), b"file");
        write(&source.join("folder/inside"), b"inside");
        write(&source.join("other"), b"other");
    })
    .await;
    let source = setup.dir.path().join("source");
    fs::remove_file(source.join("file")).unwrap();
    write(&source.join("file/now a folder"), b"precious");
    fs::remove_dir_all(source.join("folder")).unwrap();
    fs::write(source.join("folder"), b"now a file").unwrap();
    let before = setup.things("source");
    let restored = setup.restore(&[], "", Existing::Overwrite).await;
    // The file inside the blocked folder counts without a warning of its own.
    assert_eq!((restored.files, restored.failed), (1, 3), "{restored:?}");
    assert_eq!(restored.warnings.len(), 2);
    let after = setup.things("source");
    for path in ["/file/now a folder", "/folder"] {
        assert_eq!(after[path].content, before[path].content);
    }
    setup.end().await;
}

/// Somebody puts a link in place of a folder and waits for the admin to restore it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_in_the_way_leads_nowhere() {
    let setup = Setup::new("restore-link", |source| {
        write(&source.join("folder/victim"), b"from the backup");
        write(&source.join("other"), b"other");
    })
    .await;
    let source = setup.dir.path().join("source");
    let elsewhere = setup.dir.path().join("elsewhere");
    write(&elsewhere.join("victim"), b"precious");
    fs::remove_dir_all(source.join("folder")).unwrap();
    let link = source.join("folder");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    // A junction, which needs no rights, unlike a symbolic link.
    #[cfg(windows)]
    {
        let plain = |path: &Path| path.to_str().unwrap().replace("\\\\?\\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(&link), &plain(&elsewhere)])
            .output()
            .unwrap();
        assert!(made.status.success());
    }
    let restored = setup.restore(&[], "", Existing::Overwrite).await;
    assert_eq!((restored.files, restored.failed), (1, 2), "{restored:?}");
    assert_eq!(fs::read(elsewhere.join("victim")).unwrap(), b"precious");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    #[cfg(windows)]
    fs::remove_dir(&link).unwrap();
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_goes_on_after_the_agent_was_stopped() {
    let setup = Setup::new("restore-restart", |source| {
        for n in 0..8 {
            write(&source.join(format!("{n}.bin")), &noise(6_000_000, n + 1));
        }
        write(&source.join("sub/last"), b"last");
    })
    .await;
    let before = setup.things("source");
    let request = setup.request(&[], "new", Existing::Keep);
    let command = setup.server.order_restore(setup.snapshot, request).await;
    let below = setup.dir.path().join(setup.below("new", "source"));
    while !below.join("1.bin").exists() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let Setup {
        dir, server, agent, ..
    } = setup;
    agent.stop().await.unwrap();
    assert!(
        !below.join("sub").exists(),
        "stopped too late to say anything"
    );
    let status = server.app.commands.status(command).await.unwrap();
    assert!(status.result.is_none());
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let CommandResult::Restored { failed, kept, .. } = server.answer(command).await else {
        panic!("not restored");
    };
    assert!(failed == 0 && kept >= 1);
    let mut after = BTreeMap::new();
    on_disk(&below, "", &mut after);
    assert_same(&after, &before);
    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_withdrawn_restore_stops() {
    let setup = Setup::new("restore-withdrawn", |source| {
        for n in 0..12 {
            write(
                &source.join(format!("{n:02}.bin")),
                &noise(6_000_000, n + 1),
            );
        }
    })
    .await;
    let request = setup.request(&[], "new", Existing::Keep);
    let command = setup.server.order_restore(setup.snapshot, request).await;
    let below = setup.dir.path().join(setup.below("new", "source"));
    while !below.join("00.bin").exists() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let commands = &setup.server.app.commands;
    commands.cancel(command, now_ms()).await.unwrap();
    // The next one only starts when that one is over.
    let other = setup
        .restore(&["source/00.bin"], "other", Existing::Keep)
        .await;
    assert_eq!(other.files, 1);
    let names: Vec<_> = fs::read_dir(&below)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(names.len() < 12, "{names:?}");
    assert!(names.iter().all(|name| name.ends_with(".bin")), "{names:?}");
    let result = commands.status(command).await.unwrap().result;
    assert!(matches!(result, Some(CommandResult::Failed { .. })));
    setup.end().await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn attributes_come_back_on_windows() {
    use std::os::windows::fs::MetadataExt;
    let run = |args: &[&str]| {
        let done = std::process::Command::new("attrib").args(args).output();
        assert!(done.unwrap().status.success());
    };
    let plain = |path: &Path| path.to_str().unwrap().replace("\\\\?\\", "");
    let setup = Setup::new("restore-attributes", |source| {
        write(&source.join("hidden/inside"), b"x");
        write(&source.join("marked"), b"marked");
        run(&["+H", &plain(&source.join("hidden"))]);
        run(&["+R", "+H", "+S", &plain(&source.join("marked"))]);
    })
    .await;
    let source = setup.dir.path().join("source");
    let target = setup.dir.path().join(setup.below("new", "source"));
    for _ in 0..2 {
        let restored = setup.restore(&[], "new", Existing::Overwrite).await;
        assert!(restored.warnings.is_empty(), "{:?}", restored.warnings);
        for (name, attributes) in [("hidden", 0x2), ("marked", 0x7), ("hidden/inside", 0)] {
            for root in [&source, &target] {
                let meta = fs::symlink_metadata(root.join(name)).unwrap();
                assert_eq!(meta.file_attributes() & 0x7, attributes, "{name}");
            }
        }
    }
    for root in [&source, &target] {
        run(&["-R", "-H", "-S", &plain(&root.join("marked"))]);
    }
    setup.end().await;
}

/// Only a file was missing, and the folder still has the time from the backup.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_keeps_its_time_when_a_missing_file_comes_back() {
    let setup = Setup::new("restore-time", |source| {
        write(&source.join("folder/kept"), b"kept");
        write(&source.join("folder/lost"), b"lost");
    })
    .await;
    let expected = setup.things("source");
    let folder = setup.dir.path().join("source/folder");
    let time = fs::metadata(&folder).unwrap().modified().unwrap();
    fs::remove_file(folder.join("lost")).unwrap();
    #[cfg(unix)]
    let opened = fs::File::open(&folder);
    #[cfg(windows)]
    let opened = {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_FLAG_BACKUP_SEMANTICS, without which Windows opens no folder.
        let mut options = fs::File::options();
        options.write(true).custom_flags(0x0200_0000).open(&folder)
    };
    opened.unwrap().set_modified(time).unwrap();
    let restored = setup.restore(&[], "", Existing::Keep).await;
    assert_eq!((restored.files, restored.kept), (1, 1));
    assert_same(&setup.things("source"), &expected);
    setup.end().await;
}
