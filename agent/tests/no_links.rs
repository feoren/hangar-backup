//! Restores that may follow no link at all: whoever gave the order does not have the rights of the
//! agent, and somebody at the computer could put a link where the agent will write.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, DeviceToken, Existing, Platform, RestoreOrder, RestoreTarget,
};
use hangar_backup_protocol::{reason, ChunkId, ChunkRef, Entry, EntryKind, Warning};
use support::real::{make_tree, on_disk, Thing};
use support::{entries, job, run_command, settings, until, Agent, Mock, TempDir, TOKEN};

fn here() -> Platform {
    match std::env::consts::OS {
        "windows" => Platform::Windows,
        "macos" => Platform::Macos,
        _ => Platform::Linux,
    }
}

fn entry(path: &str, kind: EntryKind) -> Entry {
    Entry {
        path: path.into(),
        kind,
        modified_ns: 1_500_000_000_123_456_700,
        changed_ns: None,
        mode: (!cfg!(windows)).then_some(0o755),
        uid: None,
        gid: None,
        readonly: false,
        hidden: false,
        system: false,
    }
}

fn folder(path: &str) -> Entry {
    entry(path, EntryKind::Directory)
}

/// A file whose content is `evil`.
fn file(mock: &Mock, path: &str) -> Entry {
    let id = ChunkId::of(b"evil");
    mock.state().chunks.insert(id, b"evil".to_vec());
    let kind = EntryKind::File {
        size: 4,
        chunks: vec![ChunkRef { id, len: 4 }],
    };
    entry(path, kind)
}

/// A link to a folder: on Windows a junction, which needs no right of its own.
fn link(at: &Path, to: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    {
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(at), &plain(to)])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
    assert!(fs::symlink_metadata(at).unwrap().is_symlink());
}

fn unlink(at: &Path) {
    #[cfg(unix)]
    fs::remove_file(at).unwrap();
    #[cfg(windows)]
    fs::remove_dir(at).unwrap();
}

struct Setup {
    dir: TempDir,
    mock: Mock,
    agent: Agent,
    orders: i64,
}

struct Done {
    files: u64,
    failed: u64,
    warnings: Vec<Warning>,
}

impl Setup {
    async fn new(test: &str) -> Self {
        let dir = TempDir::new(test);
        // Below the test folders everybody may write, which a restore would name.
        #[cfg(windows)]
        support::close_to_others(dir.path());
        // A link counts otherwise when only this user could have put it there.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mock = Mock::start().await;
        {
            let mut state = mock.state();
            state.revision = 1;
            state.takes_reasons = true;
        }
        let data = dir.path().join("agent");
        fs::create_dir_all(&data).unwrap();
        hangar_backup_agent::Access {
            address: mock.address.clone(),
            fingerprint: None,
            device_id: 7,
            token: DeviceToken(TOKEN.into()),
        }
        .save(&data)
        .unwrap();
        let agent = Agent::start(settings(&data));
        Self {
            dir,
            mock,
            agent,
            orders: 100,
        }
    }

    /// Gives the order; the list may come in several pages.
    fn order(
        &mut self,
        paths: &[String],
        target: RestoreTarget,
        no_links: bool,
        pages: Vec<Vec<Entry>>,
    ) -> i64 {
        self.orders += 1;
        let mut state = self.mock.state();
        state.restore_pages = pages;
        state.commands = vec![Command {
            id: self.orders,
            action: Action::Restore(RestoreOrder {
                snapshot_id: 1,
                paths: paths.to_vec(),
                target,
                existing: Existing::Overwrite,
                platform: here(),
                same_device: true,
                copy_suffix: None,
                no_links,
            }),
        }];
        self.orders
    }

    async fn done(&self, order: i64) -> Done {
        until(&self.mock, "the result", |state| {
            state.results.iter().any(|(id, _)| *id == order)
        })
        .await;
        let state = self.mock.state();
        assert_eq!(state.violations, Vec::<String>::new());
        let (_, result) = state.results.iter().find(|(id, _)| *id == order).unwrap();
        match result.clone() {
            CommandResult::Restored {
                files,
                failed,
                warnings,
                ..
            } => Done {
                files,
                failed,
                warnings,
            },
            other => panic!("{other:?}"),
        }
    }

    fn to_folder(&self, path: &str) -> RestoreTarget {
        RestoreTarget::Folder {
            path: self.dir.protocol(path),
        }
    }

    fn things(&self, path: &str) -> BTreeMap<String, Thing> {
        let mut things = BTreeMap::new();
        on_disk(&self.dir.path().join(path), "", &mut things);
        things
    }

    async fn end(self) {
        self.agent.stop().await.unwrap();
    }
}

fn is_empty(folder: &Path) -> bool {
    fs::read_dir(folder).unwrap().next().is_none()
}

/// The first entry a link stopped is named, with a reason the interface knows.
fn assert_named(done: &Done, path: &str) {
    let named = done.warnings.iter().find(|warning| warning.path == path);
    let named = named.unwrap_or_else(|| panic!("{path} is not in {:?}", done.warnings));
    let code = named.reason.as_ref().map(|reason| reason.code.as_str());
    assert_eq!(code, Some(reason::IN_THE_WAY), "{named:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_link_on_the_way_everything_comes_back_as_it_was() {
    let mut setup = Setup::new("no-links-whole").await;
    let source = setup.dir.path().join("way/source");
    make_tree(&source);
    let before = setup.things("way/source");
    let chosen = setup.dir.protocol("way/source");
    {
        let mut state = setup.mock.state();
        state.revision = 2;
        state.jobs = vec![job(3, vec![chosen.clone()], &[])];
        state.commands = vec![run_command(11, 3)];
    }
    until(&setup.mock, "the backup", |state| state.finish.is_some()).await;
    let (list, warnings) = {
        let state = setup.mock.state();
        (entries(&state), state.finish.clone().unwrap().warnings)
    };
    assert!(warnings.is_empty(), "{warnings:?}");
    let files = list
        .iter()
        .filter(|entry| entry.kind != EntryKind::Directory)
        .count() as u64;

    fs::remove_dir_all(&source).unwrap();
    let target = setup.to_folder("new/deep");
    let below = format!(
        "new/deep/{}",
        chosen.replacen(':', "", 1).trim_start_matches('/')
    );
    for (target, path) in [
        (RestoreTarget::Original, "way/source"),
        (target, below.as_str()),
    ] {
        let paths = [chosen.clone()];
        let order = setup.order(&paths, target, true, vec![list.clone()]);
        let done = setup.done(order).await;
        assert_eq!((done.files, done.failed), (files, 0), "{:?}", done.warnings);
        let after = setup.things(path);
        assert!(after.keys().eq(before.keys()));
        for (name, thing) in &before {
            assert!(after[name] == *thing, "{path}{name} came back differently");
        }
    }
    setup.end().await;
}

/// The way to the files leads over a link that only this user can have made. That is fine for the
/// admin, not for a member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_above_what_was_chosen_is_not_followed() {
    let mut setup = Setup::new("no-links-above").await;
    let root = setup.dir.path().to_owned();
    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(elsewhere.join("docs")).unwrap();
    link(&root.join("way"), &elsewhere);
    let path = |path: &str| setup.dir.protocol(path);
    let (docs, one, sub, two) = (
        path("way/docs"),
        path("way/docs/one"),
        path("way/docs/sub"),
        path("way/docs/sub/two"),
    );
    let list = vec![
        folder(&docs),
        file(&setup.mock, &one),
        folder(&sub),
        file(&setup.mock, &two),
    ];
    let paths = [docs.clone()];
    let order = setup.order(&paths, RestoreTarget::Original, true, vec![list.clone()]);
    let done = setup.done(order).await;
    assert_eq!((done.files, done.failed), (0, 4));
    assert_named(&done, &docs);
    assert!(is_empty(&elsewhere.join("docs")));

    // A single file has no folder of the list in front of it.
    let single = [one.clone()];
    let pages = vec![vec![file(&setup.mock, &one)]];
    let order = setup.order(&single, RestoreTarget::Original, true, pages);
    let done = setup.done(order).await;
    assert_eq!((done.files, done.failed), (0, 1));
    assert_named(&done, &one);
    assert!(is_empty(&elsewhere.join("docs")));

    // The same order of the admin; Windows follows none for them either.
    let order = setup.order(&paths, RestoreTarget::Original, false, vec![list]);
    let done = setup.done(order).await;
    let followed = if cfg!(windows) { 0 } else { 2 };
    assert_eq!(done.files, followed);
    assert_eq!(elsewhere.join("docs/sub/two").exists(), !cfg!(windows));
    unlink(&root.join("way"));
    setup.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_target_that_is_a_link_or_lies_behind_one_is_not_used() {
    let mut setup = Setup::new("no-links-target").await;
    let root = setup.dir.path().to_owned();
    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(elsewhere.join("inside")).unwrap();
    link(&root.join("target"), &elsewhere);
    let (docs, one) = (setup.dir.protocol("docs"), setup.dir.protocol("docs/one"));
    let list = vec![folder(&docs), file(&setup.mock, &one)];
    for target in ["target", "target/inside", "target/new/deeper"] {
        let to = setup.to_folder(target);
        let order = setup.order(std::slice::from_ref(&docs), to, true, vec![list.clone()]);
        let done = setup.done(order).await;
        assert_eq!((done.files, done.failed), (0, 2), "{target}");
        assert_named(&done, &docs);
        assert!(is_empty(&elsewhere.join("inside")), "{target}");
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1, "{target}");
    }
    unlink(&root.join("target"));
    setup.end().await;
}

/// Between two parts of the list somebody puts a link in the place of a folder that is needed next,
/// and one in the place of the folder the restore is in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_exchanged_during_the_restore_leads_nowhere() {
    let mut setup = Setup::new("no-links-exchanged").await;
    let root = setup.dir.path().to_owned();
    let elsewhere = root.join("elsewhere");
    for folder in ["elsewhere", "base/a", "base/b", "base/c"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    let path = |path: &str| setup.dir.protocol(path);
    let base = path("base");
    let name = |name: &str| format!("{base}/{name}");
    let first = vec![
        folder(&base),
        folder(&name("a")),
        file(&setup.mock, &name("a/1")),
    ];
    let second = vec![
        file(&setup.mock, &name("a/2")),
        folder(&name("b")),
        file(&setup.mock, &name("b/1")),
        folder(&name("c")),
        file(&setup.mock, &name("c/1")),
    ];
    setup.mock.state().restore_page_held = Some(1);
    let order = setup.order(
        std::slice::from_ref(&base),
        RestoreTarget::Original,
        true,
        vec![first, second],
    );
    for _ in 0..2000 {
        if root.join("base/a/1").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    fs::remove_dir(root.join("base/b")).unwrap();
    link(&root.join("base/b"), &elsewhere);
    // Windows does not let go of a folder the restore is in. Elsewhere the files go on into the
    // folder itself, wherever it is now.
    let moved = fs::rename(root.join("base/a"), root.join("base/z")).is_ok();
    assert_eq!(moved, !cfg!(windows));
    if moved {
        link(&root.join("base/a"), &elsewhere);
    }
    setup.mock.state().restore_page_held = None;

    let done = setup.done(order).await;
    assert_eq!((done.files, done.failed), (3, 2), "{:?}", done.warnings);
    assert_named(&done, &name("b"));
    assert!(is_empty(&elsewhere));
    let a = if moved { "base/z" } else { "base/a" };
    assert_eq!(fs::read(root.join(a).join("2")).unwrap(), b"evil");
    assert_eq!(fs::read(root.join("base/c/1")).unwrap(), b"evil");
    unlink(&root.join("base/b"));
    if moved {
        unlink(&root.join("base/a"));
    }
    setup.end().await;
}

/// The same for folders that only lie on the way: each chosen path is reached from the top again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_way_to_the_next_path_is_looked_at_again() {
    let mut setup = Setup::new("no-links-again").await;
    let root = setup.dir.path().to_owned();
    let elsewhere = root.join("elsewhere");
    for folder in ["elsewhere/x", "one", "two/x"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    let paths = ["one/1", "two/x/2"].map(|path| setup.dir.protocol(path));
    let pages = paths.iter().map(|path| vec![file(&setup.mock, path)]);
    let pages: Vec<_> = pages.collect();
    setup.mock.state().restore_page_held = Some(1);
    let order = setup.order(&paths, RestoreTarget::Original, true, pages);
    for _ in 0..2000 {
        if root.join("one/1").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    fs::rename(root.join("two"), root.join("away")).unwrap();
    link(&root.join("two"), &elsewhere);
    setup.mock.state().restore_page_held = None;
    let done = setup.done(order).await;
    assert_eq!((done.files, done.failed), (1, 1), "{:?}", done.warnings);
    assert_named(&done, &paths[1]);
    assert!(is_empty(&elsewhere.join("x")) && is_empty(&root.join("away/x")));
    unlink(&root.join("two"));
    setup.end().await;
}

/// What lies on another computer follows links there, unseen from here.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_written_to_a_share() {
    let mut setup = Setup::new("no-links-share").await;
    let real = setup.dir.protocol("target");
    fs::create_dir(setup.dir.path().join("target")).unwrap();
    let share = format!("//localhost/{}${}", &real[..1], &real[2..]);
    if fs::metadata(&share).is_err() {
        eprintln!("skipped: the drive cannot be reached as a share by this user");
        setup.end().await;
        return;
    }
    let one = setup.dir.protocol("one");
    for (no_links, files) in [(true, 0), (false, 1)] {
        let target = RestoreTarget::Folder {
            path: share.clone(),
        };
        let pages = vec![vec![file(&setup.mock, &one)]];
        let order = setup.order(std::slice::from_ref(&one), target, no_links, pages);
        let done = setup.done(order).await;
        assert_eq!(done.files, files, "{:?}", done.warnings);
        assert_eq!(is_empty(&setup.dir.path().join("target")), no_links);
        if no_links {
            let warning = &done.warnings[0];
            assert!(warning.message.contains("another computer"), "{warning:?}");
        }
    }
    setup.end().await;
}
