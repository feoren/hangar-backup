//! Backed up by the agent, kept by the real server, restored by the agent, and compared with what
//! was there: contents, names, times and permissions.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::copy::copy_suffix;
use hangar_backup_protocol::Warning;

#[cfg(windows)]
#[path = "../src/testutil/oplock.rs"]
mod oplock;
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
        // The folders of an administrator are not open to everybody; below the test folders they would
        // be, and a restore into one that was there names that.
        #[cfg(windows)]
        support::close_to_others(&source);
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
            copy_label: Some("wiederhergestellt".to_owned()),
            offset_minutes: 0,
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
    // At the original place the folders are whose they were: nothing to say of who may open them.
    #[cfg(windows)]
    support::open_to_others(&source);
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
    assert!(matches!(result, Some(CommandResult::Cancelled)));
    setup.end().await;
}

/// On a share Windows cannot end the wait for a held file. The restore still says how far it is,
/// and the admin can still cancel it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_that_waits_on_a_share_still_reports_and_can_be_cancelled() {
    waits_on_a_share("restore-share", oplock::Holder::new).await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_only_a_rename_waits_for_is_not_replaced_after_the_cancel() {
    waits_on_a_share("restore-share-read", oplock::Holder::of_a_reader).await;
}

#[cfg(windows)]
async fn waits_on_a_share(test: &str, hold: fn(&Path) -> oplock::Holder) {
    let setup = Setup::new(test, |source| {
        write(&source.join("a.bin"), b"from the backup");
    })
    .await;
    let below = setup.dir.path().join(setup.below("new", "source"));
    fs::create_dir_all(&below).unwrap();
    let held = below.join("a.bin");
    fs::write(&held, "theirs").unwrap();
    let local = setup.dir.protocol("new");
    let (drive, rest) = local.split_at(2);
    let share = format!(
        "//localhost/{}$/{}",
        &drive[..1],
        rest.trim_start_matches('/')
    );
    if fs::metadata(share.replace('/', "\\")).is_err() {
        eprintln!("skipped: the drive cannot be reached as a share by this user");
        return setup.end().await;
    }
    let holder = hold(&held);
    let mut request = setup.request(&["source/a.bin"], "new", Existing::Overwrite);
    request.target = RestoreTarget::Folder { path: share };
    let command = setup.server.order_restore(setup.snapshot, request).await;
    let commands = &setup.server.app.commands;
    let told = async {
        while setup.server.app.restores.progress(command).is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    assert!(
        holder.is_asked(20_000),
        "the restore never reached the file"
    );
    tokio::time::timeout(Duration::from_secs(20), told)
        .await
        .expect("no progress while the file is held");

    commands.cancel(command, now_ms()).await.unwrap();
    // The agent goes on, but no restore begins beside the one it had to leave behind.
    let request = setup.request(&["source/a.bin"], "other", Existing::Keep);
    let second = setup.server.order_restore(setup.snapshot, request).await;
    let answer = setup.server.answer(second).await;
    assert!(
        matches!(&answer, CommandResult::Failed { message, .. }
            if message.contains("still waits") && message.contains("a.bin")),
        "{answer:?}"
    );

    holder.release();
    // What was cancelled writes nothing more, also once the file is free.
    let third = async {
        loop {
            let request = setup.request(&["source/a.bin"], "third", Existing::Keep);
            let command = setup.server.order_restore(setup.snapshot, request).await;
            if let CommandResult::Restored { files: 1, .. } = setup.server.answer(command).await {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), third)
        .await
        .expect("the agent takes no restore any more");
    assert_eq!(fs::read_to_string(&held).unwrap(), "theirs");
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

/// The text in the brackets of a copy made now: the word of [`Setup::request`] and today's date.
fn today() -> String {
    let seconds = UNIX_EPOCH.elapsed().unwrap().as_secs();
    copy_suffix(
        "wiederhergestellt",
        i64::try_from(seconds / 86_400).unwrap(),
    )
}

/// The names in `things` that `before` does not have.
fn new_names(things: &Things, before: &Things) -> Vec<String> {
    let new = things.keys().filter(|name| !before.contains_key(*name));
    new.cloned().collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_versions_stay_when_asked_and_what_is_the_same_needs_no_copy() {
    let setup = Setup::new("restore-both", make_tree).await;
    let before = setup.things("source");
    let source = setup.dir.path().join("source");
    // Changed since, gone, and one where the first name of a copy is taken by somebody else.
    fs::write(source.join("a.txt"), b"changed since").unwrap();
    fs::write(source.join("many/5.txt"), b"other!").unwrap();
    fs::remove_file(source.join("large.bin")).unwrap();
    let day = today();
    let taken = format!("a ({day}).txt");
    fs::write(source.join(&taken), b"somebody else's").unwrap();
    let changed = setup.things("source");

    let restored = setup.restore(&[], "", Existing::KeepBoth).await;
    assert!(restored.warnings.is_empty(), "{:?}", restored.warnings);
    assert_eq!(restored.failed, 0);
    let after = setup.things("source");
    let folders = before.values().filter(|thing| thing.content.is_none());
    let everything = before.len() - folders.count();
    // The file that was gone is back, and the two that changed have a copy beside them.
    assert_eq!(restored.files, 3, "{restored:?}");
    assert_eq!(restored.kept as usize, everything - 3);
    // What was there stays as it is, with its time.
    for path in ["/a.txt", "/many/5.txt", &format!("/{taken}")] {
        assert_eq!(after[path], changed[path], "{path}");
    }
    // Both copies come with the content, the time and the permissions of the backup, and the
    // taken name makes the number go up.
    let copies = new_names(&after, &changed);
    let numbered = format!("/a ({day}) (2).txt");
    let five = format!("/many/5 ({day}).txt");
    assert_eq!(copies.len(), 3, "{copies:?}");
    assert_eq!(after[&numbered], before["/a.txt"]);
    assert_eq!(after[&five], before["/many/5.txt"]);
    assert_eq!(after["/large.bin"], before["/large.bin"]);

    // The same again: the copies are the ones that the backup has, so nothing more comes.
    let again = setup.restore(&[], "", Existing::KeepBoth).await;
    // A copy from an earlier restore proves nothing now, so the changed files get the next numbers
    // and everything that is the same stays.
    assert_eq!((again.files, again.failed), (2, 0), "{again:?}");
    assert_eq!(again.kept as usize, everything - 2);
    let more = new_names(&setup.things("source"), &after);
    let third = format!("/a ({day}) (3).txt");
    let second = format!("/many/5 ({day}) (2).txt");
    assert_eq!(more.len(), 2, "{more:?}");
    assert!(more.contains(&third) && more.contains(&second), "{more:?}");
    assert_eq!(setup.things("source")[&third], before["/a.txt"]);
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_versions_stay_in_another_folder_too() {
    let setup = Setup::new("restore-both-folder", |source| {
        write(&source.join("report.docx"), b"yesterday's");
        write(&source.join("sub/report.docx"), b"deeper");
    })
    .await;
    let before = setup.things("source");
    let first = setup.restore(&[], "new", Existing::KeepBoth).await;
    assert_eq!((first.files, first.kept), (2, 0));
    let below = setup.below("new", "source");
    let there = setup.dir.path().join(&below);
    // Somebody works on in the meantime.
    fs::write(there.join("report.docx"), b"today's").unwrap();
    let second = setup.restore(&[], "new", Existing::KeepBoth).await;
    assert_eq!((second.files, second.kept), (1, 1), "{second:?}");
    let day = today();
    let things = setup.things(&below);
    assert_eq!(things["/report.docx"].content, Some(b"today's".to_vec()));
    let copy = format!("/report ({day}).docx");
    assert_eq!(things[&copy], before["/report.docx"]);
    assert_eq!(things["/sub/report.docx"], before["/sub/report.docx"]);
    // The files that were backed up are not touched.
    assert_same(&setup.things("source"), &before);
    setup.end().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_name_of_a_copy_stays_a_name_however_long() {
    let long = format!("{}.txt", "ä".repeat(125));
    assert_eq!(long.len(), 254);
    let setup = Setup::new("restore-both-long", |source| {
        write(&source.join(&long), b"long");
        write(&source.join("x".repeat(255)), b"longest");
    })
    .await;
    let source = setup.dir.path().join("source");
    fs::write(source.join(&long), b"changed").unwrap();
    fs::write(source.join("x".repeat(255)), b"changed").unwrap();
    let restored = setup.restore(&[], "", Existing::KeepBoth).await;
    assert_eq!((restored.files, restored.failed), (2, 0), "{restored:?}");
    let names: Vec<String> = fs::read_dir(&source)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 4, "{names:?}");
    assert!(names.iter().all(|name| name.len() <= 255));
    let copy = names
        .iter()
        .find(|name| name.starts_with('ä') && name.contains("(wieder"));
    assert!(copy.unwrap().ends_with(".txt"));
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_hears_how_far_a_restore_is() {
    let setup = Setup::new("restore-progress", make_tree).await;
    let before = setup.things("source");
    let request = setup.request(&[], "new", Existing::Overwrite);
    let command = setup.server.order_restore(setup.snapshot, request).await;
    let mut seen = Vec::new();
    let result = loop {
        if let Some(progress) = setup.server.app.restores.progress(command) {
            seen.push(progress);
        }
        let status = setup.server.app.commands.status(command).await.unwrap();
        if let Some(result) = status.result {
            break result;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    let CommandResult::Restored { files, bytes, .. } = result else {
        panic!("{result:?}");
    };
    assert!(!seen.is_empty(), "no word of progress during the restore");
    let folders = before.values().filter(|thing| thing.content.is_none());
    let total = (before.len() - folders.count()) as u64;
    for progress in &seen {
        assert!(progress.files <= files && progress.bytes <= bytes);
        let known = progress.total_files;
        assert!(known.is_none_or(|known| known == total), "{progress:?}");
    }
    // Over, nothing is left to tell.
    assert_eq!(setup.server.app.restores.progress(command), None);
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_with_the_same_size_and_time_counts_as_the_same_whatever_it_holds() {
    let setup = Setup::new("restore-both-same", make_tree).await;
    let source = setup.dir.path().join("source");
    let before = setup.things("source");
    // The limit of the rule, written down: the content is not read, so this is not noticed.
    fs::write(source.join("a.txt"), b"other").unwrap();
    let options = fs::File::options().write(true).open(source.join("a.txt"));
    let time = UNIX_EPOCH + Duration::new(1_000_000_000, 123_456_700);
    options.unwrap().set_modified(time).unwrap();
    assert_eq!(
        setup.things("source")["/a.txt"].modified_ns,
        before["/a.txt"].modified_ns
    );
    let restored = setup.restore(&[], "", Existing::KeepBoth).await;
    assert_eq!((restored.files, restored.failed), (0, 0), "{restored:?}");
    assert_eq!(fs::read(source.join("a.txt")).unwrap(), b"other");
    // One byte more is a change, and the copy comes.
    fs::write(source.join("a.txt"), b"other!").unwrap();
    let restored = setup.restore(&[], "", Existing::KeepBoth).await;
    assert_eq!(restored.files, 1, "{restored:?}");
    setup.end().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_of_the_same_time_that_leads_elsewhere_gets_a_copy_beside_it() {
    let setup = Setup::new("restore-both-link", make_tree).await;
    let source = setup.dir.path().join("source");
    // Another target, the time of the old link.
    let moved = source.join("moved");
    std::os::unix::fs::symlink("/elsewhere", &moved).unwrap();
    let touched = std::process::Command::new("touch")
        .arg("-h")
        .arg("-r")
        .arg(source.join("link"))
        .arg(&moved)
        .status()
        .unwrap();
    assert!(touched.success());
    fs::remove_file(source.join("link")).unwrap();
    fs::rename(&moved, source.join("link")).unwrap();
    let restored = setup.restore(&[], "", Existing::KeepBoth).await;
    assert_eq!((restored.files, restored.failed), (1, 0), "{restored:?}");
    let leads = |name: &str| fs::read_link(source.join(name)).unwrap();
    assert_eq!(leads("link"), Path::new("/elsewhere"));
    assert_eq!(leads(&format!("link ({})", today())), Path::new("a/b"));
    setup.end().await;
}

/// A server somebody took over must not get a program into the hook folder, or a server of its own
/// into the access file, by ordering a restore there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_restored_into_the_agents_own_folders() {
    let dir = TempDir::new("restore-own");
    let root = dir.path();
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let own = root.join("agent");
    let marker = root.join("the hook ran");
    let (name, program) = if cfg!(windows) {
        let marker = marker.to_str().unwrap().trim_start_matches(r"\\?\");
        (
            "evil.ps1",
            format!("Set-Content -LiteralPath '{marker}' -Value 1\n"),
        )
    } else {
        (
            "evil.sh",
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
    };
    let planted = own.join("hooks").join(name);
    write(&planted, program.as_bytes());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&planted, fs::Permissions::from_mode(0o700)).unwrap();
    }
    write(&root.join("source/file"), b"content");
    let image = root.join("disk.img");
    fs::write(&image, noise(100_000, 5)).unwrap();
    let agent = Agent::start(settings(&own));
    let job = server
        .job(
            vec![dir.protocol("agent/hooks"), dir.protocol("source")],
            Vec::new(),
        )
        .await;
    let snapshot = server.back_up(job).await;
    let image_job = server.image_job(image.to_str().unwrap()).await;
    let image_snapshot = server.back_up(image_job).await;
    fs::remove_file(&planted).unwrap();
    let access = fs::read(own.join("access.json")).unwrap();

    let request = |paths: Vec<String>, target| RestoreRequest {
        device_id: None,
        paths,
        target,
        existing: Existing::Overwrite,
        copy_label: None,
        offset_minutes: 0,
    };
    // At the original place, and into a folder of the agent, also written in another case.
    let mut orders = vec![request(
        vec![dir.protocol("agent/hooks")],
        RestoreTarget::Original,
    )];
    let mut folders = vec!["agent/hooks", "agent"];
    if cfg!(windows) {
        folders.push("AGENT/Hooks");
    }
    for folder in folders {
        let path = dir.protocol(folder);
        orders.push(request(
            vec![dir.protocol("source/file")],
            RestoreTarget::Folder { path },
        ));
    }
    let entries = |folder: &Path| {
        let mut things = BTreeMap::new();
        on_disk(folder, "", &mut things);
        things.keys().cloned().collect::<Vec<_>>()
    };
    let before = entries(&own.join("hooks"));
    for order in orders {
        let command = server.order_restore(snapshot, order).await;
        match server.answer(command).await {
            CommandResult::Restored {
                files,
                failed,
                warnings,
                ..
            } => {
                assert_eq!(files, 0, "{warnings:?}");
                assert!(failed > 0 && !warnings.is_empty());
                for warning in &warnings {
                    assert!(warning.message.contains("agent"), "{warning:?}");
                }
            }
            CommandResult::Failed { message, .. } => assert!(message.contains("agent")),
            other => panic!("{other:?}"),
        }
        assert_eq!(entries(&own.join("hooks")), before);
        assert!(!own.join("C").exists() && !own.join("hooks/C").exists());
    }
    for target in [own.join("hooks").join(name), own.join("access.json")] {
        let target = target
            .to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned();
        let command = server
            .order_image_restore(image_snapshot, &target, true)
            .await;
        match server.answer(command).await {
            CommandResult::Failed { message, .. } => {
                assert!(message.contains("agent"), "{message}")
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(!planted.exists());
    assert_eq!(fs::read(own.join("access.json")).unwrap(), access);
    assert_eq!(entries(&own.join("hooks")), before);

    // Nothing is there that a job could name, so no program of the server's ever runs.
    assert_eq!(entries(&own.join("hooks")).len(), 1);
    assert!(!marker.exists());

    agent.stop().await.unwrap();
    server.stop().await;
}
