//! Restores from a server whose file list is not what it should be: another device may have written
//! it, or it names what this system cannot hold.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use hangar_backup_agent::testing::Hooks;
use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, DeviceToken, Existing, Platform, RestoreOrder, RestoreTarget,
};
use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind};
#[cfg(windows)]
use support::{close_to_others, open_to_others};
use support::{settings, until, Agent, Mock, State, TempDir, TOKEN};

fn entry(path: &str, kind: EntryKind) -> Entry {
    Entry {
        path: path.into(),
        kind,
        modified_ns: 1_500_000_000_000_000_000,
        changed_ns: None,
        mode: Some(0o755),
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

/// A file whose content is its own path.
fn file(path: &str) -> Entry {
    let chunk = ChunkRef {
        id: ChunkId::of(path.as_bytes()),
        len: u32::try_from(path.len()).unwrap(),
    };
    let kind = EntryKind::File {
        size: path.len() as u64,
        chunks: vec![chunk],
    };
    entry(path, kind)
}

fn link(path: &str, target: &str) -> Entry {
    let target = target.into();
    entry(
        path,
        EntryKind::Symlink {
            target,
            folder: true,
        },
    )
}

struct Setup {
    dir: TempDir,
    mock: Mock,
    agent: Agent,
}

/// An agent that restores a list from a Linux device below `target`.
async fn setup(test: &str, paths: &[&str], pages: Vec<Vec<Entry>>) -> Setup {
    setup_with(test, paths, pages, |_| {}).await
}

fn command(id: i64, dir: &TempDir, paths: &[&str]) -> Command {
    Command {
        id,
        action: Action::Restore(RestoreOrder {
            snapshot_id: 1,
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            target: RestoreTarget::Folder {
                path: dir.protocol("target"),
            },
            existing: Existing::Keep,
            platform: Platform::Linux,
            same_device: false,
            copy_suffix: None,
            no_links: false,
        }),
    }
}

fn order(state: &mut State) -> &mut RestoreOrder {
    match &mut state.commands[0].action {
        Action::Restore(order) => order,
        other => panic!("{other:?}"),
    }
}

/// Puts something where the restore will find it.
fn in_target(state: &mut State, path: &str) -> PathBuf {
    let RestoreTarget::Folder { path: target } = &order(state).target else {
        panic!("no folder");
    };
    let path = PathBuf::from(target).join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

/// The time every entry here has.
const SECONDS: u64 = 1_500_000_000;

fn time_of(path: &Path) -> u64 {
    let time = fs::metadata(path).unwrap().modified().unwrap();
    time.duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// What a restore of this backup writes into `/h` while it is not finished.
fn marker_of_h(path: &Path) -> String {
    let target = path.to_str().unwrap().replace('\\', "/");
    let marker = format!("hangar-backup/restore-marker/v1\01\0/h\0{target}\0");
    ChunkId::of(marker.as_bytes()).to_string()
}

/// `spoil` changes the server's state before the agent starts.
async fn setup_with(
    test: &str,
    paths: &[&str],
    pages: Vec<Vec<Entry>>,
    spoil: impl FnOnce(&mut State),
) -> Setup {
    let dir = TempDir::new(test);
    let mock = Mock::start().await;
    {
        let mut state = mock.state();
        for entry in pages.iter().flatten() {
            let content = entry.path.clone().into_bytes();
            state.chunks.insert(ChunkId::of(&content), content);
        }
        state.restore_pages = pages;
        state.commands = vec![command(5, &dir, paths)];
        spoil(&mut state);
    }
    hangar_backup_agent::Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(&dir.path().join("agent"))
    .unwrap();
    let agent = Agent::start(settings(&dir.path().join("agent")));
    Setup { dir, mock, agent }
}

impl Setup {
    async fn result(&self) -> CommandResult {
        until(&self.mock, "a result", |state| !state.results.is_empty()).await;
        let state = self.mock.state();
        assert_eq!(state.violations, Vec::<String>::new());
        state.results[0].1.clone()
    }

    /// Another restore into the same folder.
    async fn again(&self, id: i64, list: Vec<Entry>) -> CommandResult {
        {
            let mut state = self.mock.state();
            for entry in &list {
                let content = entry.path.clone().into_bytes();
                state.chunks.insert(ChunkId::of(&content), content);
            }
            state.restore_pages = vec![list];
            state.commands = vec![command(id, &self.dir, &[])];
        }
        let done = |state: &State| state.results.iter().any(|(of, _)| *of == id);
        until(&self.mock, "another result", done).await;
        let state = self.mock.state();
        let result = state.results.iter().find(|(of, _)| *of == id);
        result.unwrap().1.clone()
    }

    fn target(&self, path: &str) -> PathBuf {
        self.dir.path().join("target").join(path)
    }
}

/// Files, failed ones and the texts of the warnings.
fn restored(result: CommandResult) -> (u64, u64, Vec<String>) {
    let CommandResult::Restored {
        files,
        failed,
        warnings,
        ..
    } = result
    else {
        panic!("{result:?}");
    };
    let texts = warnings.into_iter().map(|warning| warning.message);
    (files, failed, texts.collect())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_out_of_order_ends_the_restore() {
    let lists = [
        ("through-a-link", vec![link("/h", "/tmp"), file("/h/x")]),
        ("below-a-file", vec![file("/h"), file("/h/x")]),
        ("unsorted", vec![folder("/h"), file("/h/b"), file("/h/a")]),
        ("twice", vec![folder("/h"), file("/h/b"), file("/h/b")]),
        ("no-folder", vec![folder("/h"), file("/h/sub/x")]),
        ("climbs", vec![folder("/h"), file("/h/../../x")]),
        ("not-chosen", vec![folder("/h"), file("/other")]),
        ("a-share", vec![folder("//h/share"), file("//h/share/x")]),
    ];
    for (test, list) in lists {
        // Also when the break is between two pages.
        for size in [1, 9] {
            let pages = list.chunks(size).map(<[Entry]>::to_vec).collect();
            let name = format!("hostile-{test}-{size}");
            let setup = setup(&name, &["/h", "//h/share"], pages).await;
            let CommandResult::Failed { message, .. } = setup.result().await else {
                panic!("{test} was restored");
            };
            assert!(message.contains("not in order"), "{test}: {message}");
            assert!(!setup.dir.path().join("x").exists(), "{test}");
            assert!(!setup.target("h/x").exists(), "{test}");
            setup.agent.stop().await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn names_this_system_cannot_tell_apart_or_hold_are_named() {
    let names = ["A.txt", "a.txt", "a:b", "nul", "ok", "trailing."];
    let mut list = vec![folder("/h")];
    list.extend(names.iter().map(|name| file(&format!("/h/{name}"))));
    let setup = setup("hostile-names", &[], vec![list]).await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!(files + failed, names.len() as u64);
    assert_eq!(warnings.len() as u64, failed);
    assert_eq!(fs::read(setup.target("h/A.txt")).unwrap(), b"/h/A.txt");
    assert_eq!(fs::read(setup.target("h/ok")).unwrap(), b"/h/ok");
    let expected = match std::env::consts::OS {
        "windows" => 4,
        "macos" => 1,
        _ => 0,
    };
    assert_eq!(failed, expected, "{warnings:?}");
    setup.agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn content_that_was_not_backed_up_is_never_written() {
    let list = vec![
        folder("/h"),
        file("/h/bad"),
        file("/h/good"),
        file("/h/lost"),
    ];
    let setup = setup_with("hostile-content", &[], vec![Vec::new(), list], |state| {
        let bad = ChunkId::of(b"/h/bad");
        state.swapped.insert(bad, b"/h/BAD".to_vec());
        state.chunks.remove(&ChunkId::of(b"/h/lost"));
    })
    .await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!((files, failed), (1, 2));
    assert!(warnings.iter().all(|text| text.contains("damaged")));
    assert!(setup.target("h/good").exists());
    let left = fs::read_dir(setup.target("h")).unwrap().count();
    assert_eq!(left, 1, "nothing half written stays");
    setup.agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_that_ends_early_names_what_had_failed_until_then() {
    let pages = vec![vec![folder("/h"), file("/h/lost")], vec![file("/a")]];
    let setup = setup_with("hostile-early", &[], pages, |state| {
        state.chunks.remove(&ChunkId::of(b"/h/lost"));
    })
    .await;
    let CommandResult::Failed {
        message, warnings, ..
    } = setup.result().await
    else {
        panic!("it was restored");
    };
    assert!(message.contains("Ended early"), "{message}");
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].path, "/h/lost");
    setup.agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_result_is_sent_again_without_restoring_again() {
    let list = vec![folder("/h"), file("/h/x")];
    // Refused, not only lost: the agent gives up until the command comes again.
    let setup = setup_with("hostile-result", &[], vec![list], |state| {
        state.result_error = Some((422, 1));
    })
    .await;
    let (files, ..) = restored(setup.result().await);
    assert_eq!(files, 1);
    // A second restore would find the file and keep it.
    let results = setup.mock.state().results.len();
    assert_eq!(results, 1);
    setup.agent.stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_program_does_not_come_back_with_the_rights_of_another_owner() {
    use std::os::unix::fs::PermissionsExt;
    let mut program = file("/h/program");
    program.mode = Some(0o6755);
    let mut private = file("/h/private");
    private.mode = None;
    let list = vec![folder("/h"), private, program];
    let setup = setup("hostile-setuid", &[], vec![list]).await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!((files, failed, warnings.len()), (2, 0, 1), "{warnings:?}");
    assert!(warnings[0].contains("left out for safety"));
    let mode = |path| {
        fs::metadata(setup.target(path))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    };
    assert_eq!(mode("h/program"), 0o755);
    assert_eq!(mode("h/private"), 0o600, "unknown permissions stay private");
    setup.agent.stop().await.unwrap();
}

fn kept(result: &CommandResult) -> u64 {
    match result {
        CommandResult::Restored { kept, .. } => *kept,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_missing_stays_missing_the_second_time() {
    let list = || vec![folder("/h"), file("/h/A.txt"), file("/h/a.txt")];
    let setup = setup("hostile-again", &[], vec![list()]).await;
    let (files, failed, _) = restored(setup.result().await);
    assert_eq!(files + failed, 2);
    let again = setup.again(6, list()).await;
    assert_eq!(kept(&again), files);
    assert_eq!(restored(again).1, failed, "it is still not there");
    setup.agent.stop().await.unwrap();
}

/// The order comes from the server, but its text for the copies is checked once more here.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_never_gets_a_name_that_leaves_its_folder() {
    for suffix in [
        None,
        Some("../x"),
        Some("a/b"),
        Some("a\\b"),
        Some(""),
        Some("x)"),
    ] {
        let list = vec![folder("/h"), file("/h/x")];
        let setup = setup_with("hostile-copy", &[], vec![list], |state| {
            order(state).existing = Existing::KeepBoth;
            order(state).copy_suffix = suffix.map(str::to_owned);
            fs::write(in_target(state, "h/x"), b"precious").unwrap();
        })
        .await;
        let (files, failed, warnings) = restored(setup.result().await);
        assert_eq!((files, failed), (0, 1), "{suffix:?} {warnings:?}");
        assert_eq!(fs::read(setup.target("h/x")).unwrap(), b"precious");
        let names = fs::read_dir(setup.target("h")).unwrap();
        assert_eq!(names.count(), 1, "{suffix:?}: nothing new anywhere");
        assert!(!setup.dir.path().join("x").exists());
        setup.agent.stop().await.unwrap();
    }
}

/// Windows finds a file by its short name as well, on drives that have them.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_short_name_does_not_lead_to_another_file() {
    for existing in [Existing::Keep, Existing::Overwrite] {
        let list = vec![folder("/h"), file("/h/longfi~1.txt")];
        let setup = setup_with("hostile-short", &[], vec![list], |state| {
            order(state).existing = existing;
            fs::write(in_target(state, "h/longfilename.txt"), b"precious").unwrap();
        })
        .await;
        let result = setup.result().await;
        let precious = fs::read(setup.target("h/longfilename.txt"));
        assert_eq!(precious.unwrap(), b"precious");
        assert_eq!(kept(&result), 0);
        let (files, failed, warnings) = restored(result);
        if files == 1 {
            eprintln!("NOT CHECKED: this drive has no short names");
        } else {
            assert_eq!(failed, 1);
            assert!(warnings[0].contains("short name"), "{warnings:?}");
        }
        setup.agent.stop().await.unwrap();
    }
}

/// A folder that was there before the restore and that others may change is told, one that only
/// the system, the administrators and the agent's user may change is not.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_others_can_change_is_named() {
    for open in [true, false] {
        let list = vec![folder("/h"), file("/h/x")];
        let setup = setup_with("hostile-acl", &[], vec![list], |state| {
            let path = in_target(state, "h");
            match open {
                true => open_to_others(path.parent().unwrap()),
                false => close_to_others(path.parent().unwrap()),
            }
            fs::create_dir(&path).unwrap();
        })
        .await;
        let (files, failed, warnings) = restored(setup.result().await);
        assert_eq!((files, failed), (1, 0), "{warnings:?}");
        let named = warnings
            .iter()
            .filter(|text| text.contains("everyone who can sign in"));
        assert_eq!(named.count(), usize::from(open), "{warnings:?}");
        setup.agent.stop().await.unwrap();
    }
}

/// The marker of a restore that was cut off counts only in a folder that nobody else may write in:
/// otherwise they could have put it there, to have the folder set to what they like.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_marker_in_a_folder_others_can_write_in_is_not_believed() {
    for open in [true, false] {
        let list = vec![folder("/h"), file("/h/x")];
        let setup = setup_with("hostile-marker", &[], vec![list], |state| {
            let path = in_target(state, "h");
            match open {
                true => open_to_others(path.parent().unwrap()),
                false => close_to_others(path.parent().unwrap()),
            }
            fs::create_dir(&path).unwrap();
            fs::write(path.join(".hangar-backup-restore.new"), marker_of_h(&path)).unwrap();
        })
        .await;
        let (files, failed, _) = restored(setup.result().await);
        assert_eq!((files, failed), (1, 0));
        // Believed, the folder is finished with the time of the backup.
        assert_eq!(time_of(&setup.target("h")) == SECONDS, !open);
        setup.agent.stop().await.unwrap();
    }
}

/// Another name of the file that is replaced may belong to somebody else: a restore replaces the
/// name it was asked for and writes through no link.
#[tokio::test(flavor = "multi_thread")]
async fn replacing_a_name_does_not_write_into_the_other_names_of_its_file() {
    let list = vec![folder("/h"), file("/h/a")];
    let setup = setup_with("hostile-shared", &[], vec![list], |state| {
        order(state).existing = Existing::Overwrite;
        let a = in_target(state, "h/a");
        fs::write(a.with_file_name("theirs"), b"theirs").unwrap();
        fs::hard_link(a.with_file_name("theirs"), &a).unwrap();
    })
    .await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!((files, failed), (1, 0), "{warnings:?}");
    assert_eq!(fs::read(setup.target("h/a")).unwrap(), b"/h/a");
    assert_eq!(fs::read(setup.target("h/theirs")).unwrap(), b"theirs");
    setup.agent.stop().await.unwrap();
}

/// Windows keeps the read-only mark with the file and not with the name, so taking it off to replace
/// one name would take it off the others.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_read_only_file_with_other_names_keeps_its_mark() {
    let list = vec![folder("/h"), file("/h/a")];
    let setup = setup_with("hostile-shared-read-only", &[], vec![list], |state| {
        order(state).existing = Existing::Overwrite;
        let a = in_target(state, "h/a");
        let theirs = a.with_file_name("theirs");
        fs::write(&theirs, b"theirs").unwrap();
        let mut permissions = fs::metadata(&theirs).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&theirs, permissions).unwrap();
        fs::hard_link(&theirs, &a).unwrap();
    })
    .await;
    let (files, failed, _) = restored(setup.result().await);
    assert_eq!((files, failed), (0, 1));
    let theirs = setup.target("h/theirs");
    assert!(fs::metadata(&theirs).unwrap().permissions().readonly());
    assert_eq!(fs::read(setup.target("h/a")).unwrap(), b"theirs");
    setup.agent.stop().await.unwrap();
    let mut permissions = fs::metadata(&theirs).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)] // Windows only: no mode is involved.
    permissions.set_readonly(false);
    fs::set_permissions(&theirs, permissions).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_an_earlier_restore_made_is_finished_by_the_next() {
    let list = vec![folder("/h"), folder("/h/other"), file("/h/x")];
    let setup = setup_with("hostile-crash", &[], vec![list], |state| {
        #[cfg(windows)]
        {
            // The folder is not the one that is looked at here.
            let target = in_target(state, "h");
            close_to_others(target.parent().unwrap());
        }
        // As an agent leaves it that was stopped inside, whatever the number of its order was.
        let new = in_target(state, "h/.hangar-backup-restore.new");
        fs::write(&new, marker_of_h(new.parent().unwrap())).unwrap();
        fs::write(new.with_extension("tmp"), b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let closed = fs::Permissions::from_mode(0o700);
            fs::set_permissions(in_target(state, "h"), closed).unwrap();
        }
        fs::create_dir(in_target(state, "h/other")).unwrap();
    })
    .await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!((files, failed, warnings.len()), (1, 0, 0), "{warnings:?}");
    assert_eq!(time_of(&setup.target("h")), SECONDS);
    assert_ne!(time_of(&setup.target("h/other")), SECONDS, "not its folder");
    let names = fs::read_dir(setup.target("h")).unwrap();
    assert_eq!(names.count(), 2, "nothing of the restore stays");
    setup.agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_restores_own_names_are_not_taken_from_a_list() {
    let name = "/h/.hangar-backup-restore.new";
    let list = vec![folder("/h"), file(name), file("/h/x")];
    let setup = setup("hostile-marker", &[], vec![list]).await;
    let (files, failed, _) = restored(setup.result().await);
    assert_eq!((files, failed), (1, 1));
    assert_eq!(time_of(&setup.target("h")), SECONDS);
    setup.agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_part_of_the_list_is_named() {
    let pages = vec![
        vec![folder("/h"), file("/h/a")],
        vec![file("/h/b")],
        vec![file("/h/c")],
    ];
    let chosen = ["/h/a", "/h/b", "/h/c"];
    let setup = setup_with("hostile-page", &chosen, pages, |state| {
        state.restore_page_error = Some((1, 410));
    })
    .await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!((files, failed), (2, 2), "{warnings:?}");
    assert!(warnings.iter().all(|text| text.contains("damaged")));
    setup.agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_with_another_protocol_does_not_end_the_agent() {
    let list = vec![folder("/h"), file("/h/x")];
    let setup = setup_with("hostile-protocol", &[], vec![list], |state| {
        state.restore_outdated = 1;
    })
    .await;
    let (files, failed, _) = restored(setup.result().await);
    assert_eq!((files, failed), (1, 0));
    assert_eq!(setup.mock.state().restore_outdated, 0);
    setup.agent.stop().await.unwrap();
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{chown, symlink, MetadataExt, PermissionsExt};
    use std::time::Duration;

    use hangar_backup_agent::platform;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// The folders above an entry are missing from the list, and a link lies there.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_of_an_earlier_restore_is_not_followed() {
        let outside = TempDir::new("hostile-outside");
        let list = vec![link("/h/x", outside.path().to_str().unwrap())];
        let setup = setup("hostile-link", &[], vec![list]).await;
        let (files, ..) = restored(setup.result().await);
        assert_eq!(files, 1);
        let (files, failed, _) = restored(setup.again(6, vec![file("/h/x/sub/evil")]).await);
        assert_eq!((files, failed), (0, 1));
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        setup.agent.stop().await.unwrap();
    }

    /// The same at the original place, where links above the chosen path are followed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_at_the_chosen_path_is_not_followed() {
        let outside = TempDir::new("hostile-outside-chosen");
        let dir = TempDir::new("hostile-chosen");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        symlink(outside.path(), dir.path().join("x")).unwrap();
        let chosen = dir.protocol("x");
        let list = vec![file(&dir.protocol("x/sub/evil"))];
        let setup = setup_with("hostile-chosen-agent", &[&chosen], vec![list], |state| {
            order(state).target = RestoreTarget::Original;
            order(state).platform = platform();
            order(state).same_device = true;
        })
        .await;
        let (files, failed, _) = restored(setup.result().await);
        assert_eq!((files, failed), (0, 2), "and the chosen folder is missing");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        setup.agent.stop().await.unwrap();
    }

    /// Somebody who may write in a folder puts a file of the agent there as a marker.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_marker_does_not_change_a_folder_in_use() {
        let mut open = folder("/h");
        open.mode = Some(0o777);
        let setup = setup_with("hostile-planted", &[], vec![vec![open]], |state| {
            let marker = in_target(state, "h/.hangar-backup-restore.new");
            fs::write(&marker, b"").unwrap();
            let closed = fs::Permissions::from_mode(0o755);
            fs::set_permissions(marker.parent().unwrap(), closed).unwrap();
        })
        .await;
        setup.result().await;
        assert_eq!(mode(&setup.target("h")), 0o755);
        setup.agent.stop().await.unwrap();
    }

    /// The same within one list, where the system ignores case.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_is_not_followed_under_another_case() {
        let outside = TempDir::new("hostile-outside-case");
        let target = outside.path().to_str().unwrap();
        let list = vec![link("/h/A", target), file("/h/a/evil")];
        let setup = setup("hostile-case", &[], vec![list]).await;
        setup.result().await;
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        setup.agent.stop().await.unwrap();
    }

    /// Only the device a backup is from has links of its own on the way to its files.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_original_place_is_reached_through_a_link_on_the_same_device_only() {
        for same_device in [true, false] {
            let dir = TempDir::new("hostile-way");
            fs::create_dir(dir.path().join("real")).unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
            symlink("real", dir.path().join("way")).unwrap();
            let list = vec![file(&dir.protocol("way/x"))];
            let setup = setup_with("hostile-original", &[], vec![list], |state| {
                order(state).target = RestoreTarget::Original;
                order(state).platform = platform();
                order(state).same_device = same_device;
            })
            .await;
            let (files, failed, _) = restored(setup.result().await);
            assert_eq!((files, failed), (same_device.into(), (!same_device).into()));
            assert_eq!(dir.path().join("real/x").exists(), same_device);
            setup.agent.stop().await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_of_an_unknown_owner_does_not_run_as_the_agent() {
        let dir = TempDir::new("hostile-unknown");
        let mut program = file(&dir.protocol("program"));
        program.mode = Some(0o4755);
        let setup = setup_with("hostile-unknown-agent", &[], vec![vec![program]], |state| {
            order(state).target = RestoreTarget::Original;
            order(state).platform = platform();
            order(state).same_device = true;
        })
        .await;
        let (files, _, warnings) = restored(setup.result().await);
        assert_eq!((files, warnings.len()), (1, 1), "{warnings:?}");
        assert_eq!(mode(&dir.path().join("program")), 0o755);
        setup.agent.stop().await.unwrap();
    }

    /// Who may enter a folder was changed since the backup. That does not change its time.
    #[tokio::test(flavor = "multi_thread")]
    async fn keeping_does_not_open_a_folder_again() {
        let list = vec![folder("/h"), file("/h/x")];
        let setup = setup_with("hostile-tightened", &[], vec![list], |state| {
            let path = in_target(state, "h");
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            let time = UNIX_EPOCH + Duration::from_secs(SECONDS);
            fs::File::open(&path).unwrap().set_modified(time).unwrap();
        })
        .await;
        let (files, failed, _) = restored(setup.result().await);
        assert_eq!((files, failed), (1, 0));
        assert_eq!(mode(&setup.target("h")), 0o700);
        assert_eq!(time_of(&setup.target("h")), SECONDS);
        setup.agent.stop().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_names_of_one_file_are_both_kept() {
        let list = vec![folder("/h"), file("/h/a"), file("/h/b")];
        let setup = setup_with("hostile-hard-links", &[], vec![list], |state| {
            let a = in_target(state, "h/a");
            fs::write(&a, b"both").unwrap();
            fs::hard_link(&a, a.with_file_name("b")).unwrap();
        })
        .await;
        let result = setup.result().await;
        assert_eq!(kept(&result), 2);
        assert_eq!(restored(result).1, 0);
        setup.agent.stop().await.unwrap();
    }

    /// Owners can only be told apart by root.
    #[tokio::test(flavor = "multi_thread")]
    async fn files_of_another_device_are_not_given_to_strangers() {
        let mut private = folder("/h");
        let mut letter = file("/h/letter");
        for entry in [&mut private, &mut letter] {
            (entry.uid, entry.gid) = (Some(65534), Some(65534));
        }
        let mut given = 0;
        let setup = setup_with("hostile-owner", &[], vec![vec![private, letter]], |state| {
            let path = in_target(state, "h");
            fs::create_dir(&path).unwrap();
            given = u64::from(chown(&path, Some(65534), Some(65534)).is_ok());
        })
        .await;
        if given == 0 {
            eprintln!(
                "NOT CHECKED: a folder of somebody else, because this test does not run as root"
            );
        }
        let (files, failed, warnings) = restored(setup.result().await);
        assert_eq!((files, failed), (1, 0));
        let named = warnings.iter().filter(|text| text.contains("another user"));
        assert_eq!(named.count() as u64, given, "{warnings:?}");
        assert!(warnings.iter().any(|text| text.contains("owner is not")));
        let letter = fs::metadata(setup.target("h/letter")).unwrap();
        assert_ne!(letter.uid(), 65534);
        // Also when the folder itself is not in the list.
        let (_, _, warnings) = restored(setup.again(6, vec![file("/h/other")]).await);
        assert_eq!(warnings.len() as u64, given, "{warnings:?}");
        setup.agent.stop().await.unwrap();
    }
}

/// Small new files are written side by side. None of them may pass for another, and what a
/// restore that was cut off left of them goes away.
#[tokio::test(flavor = "multi_thread")]
async fn many_small_files_are_told_apart_and_nothing_half_written_stays() {
    // `F07` comes first in the list and is likely still on the way when `f07` is looked at.
    let mut names = vec!["F07".to_owned()];
    names.extend((0..40).map(|n| format!("f{n:02}")));
    let mut list = vec![folder("/h")];
    list.extend(names.iter().map(|name| file(&format!("/h/{name}"))));
    let setup = setup("hostile-many", &[], vec![list.clone()]).await;
    let (files, failed, warnings) = restored(setup.result().await);
    let clashes = u64::from(cfg!(any(windows, target_os = "macos")));
    assert_eq!(failed, clashes, "{warnings:?}");
    assert_eq!(files, names.len() as u64 - clashes);
    assert_eq!(fs::read(setup.target("h/F07")).unwrap(), b"/h/F07");
    assert_eq!(time_of(&setup.target("h/f39")), SECONDS);
    let here = || {
        let entries = fs::read_dir(setup.target("h")).unwrap();
        entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(here().len() as u64, files, "{:?}", here());

    for number in [0, 15] {
        let left = format!("h/.hangar-backup-restore.tmp.{number}");
        fs::write(setup.target(&left), b"half").unwrap();
    }
    fs::remove_file(setup.target("h/f20")).unwrap();
    let (files, _, _) = restored(setup.again(6, list).await);
    assert_eq!(files, 1);
    assert_eq!(fs::read(setup.target("h/f20")).unwrap(), b"/h/f20");
    assert_eq!(
        here().len() as u64,
        names.len() as u64 - clashes,
        "{:?}",
        here()
    );
    setup.agent.stop().await.unwrap();
}

/// Names that only these two tests have, since the hook sees every restore of this process.
#[tokio::test(flavor = "multi_thread")]
async fn warnings_of_files_on_the_way_come_before_that_of_a_damaged_part() {
    let hooks = Hooks::take();
    hooks.before_place(|name| match name {
        "told-first" => Err(std::io::ErrorKind::PermissionDenied.into()),
        _ => Ok(()),
    });
    let pages = vec![
        vec![folder("/h"), file("/h/told-first")],
        vec![file("/h/u")],
        vec![file("/h/v")],
    ];
    let setup = setup_with("hostile-order", &[], pages, |state| {
        state.restore_page_error = Some((1, 410));
    })
    .await;
    let (files, failed, warnings) = restored(setup.result().await);
    assert_eq!((files, failed), (1, 2), "{warnings:?}");
    assert!(warnings[0].starts_with("Not restored"), "{warnings:?}");
    assert!(warnings[1].contains("damaged"), "{warnings:?}");
    setup.agent.stop().await.unwrap();
}
