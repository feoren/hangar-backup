//! A trial restore: a few files into a folder of the agent's own, compared and removed again.

mod support;

use std::fs;
use std::path::Path;

use hangar_backup_protocol::agent::{Action, Command, CommandResult, DeviceToken, Platform};
use hangar_backup_protocol::{reason, ChunkId, ChunkRef, Entry, EntryKind};
use support::real::{now_ms, Server};
use support::{settings, until, Agent, Mock, TempDir, TOKEN};

const HERE: Platform = if cfg!(windows) {
    Platform::Windows
} else {
    Platform::Linux
};

/// The path in the backup of something in the folder that was backed up.
fn path(dir: &TempDir, name: &str) -> String {
    dir.protocol(&format!("data/{name}"))
}

/// A file of the snapshot and its content, which is still at the device.
fn file(mock: &Mock, dir: &TempDir, name: &str, content: &[u8]) -> Entry {
    let original = dir.path().join("data").join(name);
    fs::create_dir_all(original.parent().unwrap()).unwrap();
    fs::write(original, content).unwrap();
    listed(mock, &path(dir, name), content)
}

/// A file of the snapshot and its content.
fn listed(mock: &Mock, path: &str, content: &[u8]) -> Entry {
    let id = ChunkId::of(content);
    mock.state().chunks.insert(id, content.to_vec());
    let chunk = ChunkRef {
        id,
        len: u32::try_from(content.len()).unwrap(),
    };
    Entry {
        path: path.into(),
        kind: EntryKind::File {
            size: content.len() as u64,
            chunks: vec![chunk],
        },
        modified_ns: 1_500_000_000_000_000_000,
        changed_ns: None,
        mode: Some(0o400),
        uid: None,
        gid: None,
        readonly: true,
        hidden: false,
        system: false,
    }
}

fn folder(path: &str) -> Entry {
    Entry {
        path: path.into(),
        kind: EntryKind::Directory,
        modified_ns: 1_500_000_000_000_000_000,
        changed_ns: None,
        mode: Some(0o500),
        uid: None,
        gid: None,
        readonly: false,
        hidden: false,
        system: false,
    }
}

/// Has the agent try these files and returns its answer.
async fn tried(
    dir: &TempDir,
    mock: &Mock,
    paths: &[String],
    pages: Vec<Vec<Entry>>,
) -> CommandResult {
    hangar_backup_agent::Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(dir.path())
    .unwrap();
    {
        let mut state = mock.state();
        state.restore_pages = pages;
        // What was shown counts for its own order only.
        state.shown.clear();
        state.commands = vec![Command {
            id: 9,
            action: Action::TryRestore {
                snapshot_id: 1,
                paths: paths.to_vec(),
                platform: HERE,
            },
        }];
    }
    let agent = Agent::start(settings(dir.path()));
    until(mock, "the trial is answered", |state| {
        !state.results.is_empty()
    })
    .await;
    agent.stop().await.unwrap();
    assert!(mock.state().violations.is_empty());
    mock.state().results.remove(0).1
}

fn nothing_left(dir: &Path) {
    let trial = dir.join("trial");
    let left = fs::read_dir(&trial).map_or(0, Iterator::count);
    assert_eq!(left, 0, "{}", trial.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn files_that_come_back_the_same_are_counted_and_nothing_is_left() {
    let dir = TempDir::new("trial-good");
    let mock = Mock::start().await;
    let list = vec![
        folder(&dir.protocol("data")),
        file(&mock, &dir, "a", b"first"),
        file(&mock, &dir, "b", b"second file"),
    ];
    let result = tried(&dir, &mock, &[path(&dir, "a"), path(&dir, "b")], vec![list]).await;
    let CommandResult::Restored {
        files,
        bytes,
        kept,
        failed,
        warnings,
    } = result
    else {
        panic!("{result:?}");
    };
    assert_eq!((files, bytes, kept, failed), (2, 16, 0, 0), "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    nothing_left(dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_does_not_come_back_is_counted_and_named() {
    let dir = TempDir::new("trial-damaged");
    let mock = Mock::start().await;
    let list = vec![
        folder(&dir.protocol("data")),
        file(&mock, &dir, "a", b"first"),
        file(&mock, &dir, "b", b"second file"),
    ];
    mock.state()
        .swapped
        .insert(ChunkId::of(b"second file"), b"SECOND FILE".to_vec());
    let gone = dir.path().join("data").join("gone");
    fs::write(gone, "not in the list").unwrap();
    let paths = ["a", "b", "gone"].map(|name| path(&dir, name));
    let result = tried(&dir, &mock, &paths, vec![list]).await;
    let CommandResult::Restored {
        files,
        failed,
        warnings,
        ..
    } = result
    else {
        panic!("{result:?}");
    };
    assert_eq!((files, failed), (1, 2), "{warnings:?}");
    let named: Vec<_> = warnings.iter().map(|warning| &*warning.path).collect();
    assert_eq!(named, [&*paths[1], &*paths[2]]);
    nothing_left(dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn more_than_a_trial_takes_is_refused() {
    let dir = TempDir::new("trial-many");
    let mock = Mock::start().await;
    let names: Vec<String> = (0..16).map(|n| n.to_string()).collect();
    let mut list = vec![folder(&dir.protocol("data"))];
    list.extend(
        names
            .iter()
            .map(|name| file(&mock, &dir, name, name.as_bytes())),
    );
    let paths: Vec<String> = names.iter().map(|name| path(&dir, name)).collect();
    let result = tried(&dir, &mock, &paths, vec![list]).await;
    assert!(matches!(result, CommandResult::Failed { .. }), "{result:?}");
    nothing_left(dir.path());
}

/// Two files of 101 MiB together are over the limit; one alone of any size is not.
#[tokio::test(flavor = "multi_thread")]
async fn too_much_data_in_several_files_is_refused() {
    let dir = TempDir::new("trial-large");
    let mock = Mock::start().await;
    let mut list = vec![folder(&dir.protocol("data"))];
    for name in ["a", "b"] {
        let mut entry = file(&mock, &dir, name, name.as_bytes());
        if let EntryKind::File { size, chunks } = &mut entry.kind {
            let len = 4 * 1024 * 1024;
            *chunks = vec![
                ChunkRef {
                    id: chunks[0].id,
                    len
                };
                26
            ];
            *size = 26 * u64::from(len);
        }
        list.push(entry);
    }
    let result = tried(&dir, &mock, &[path(&dir, "a"), path(&dir, "b")], vec![list]).await;
    let CommandResult::Failed { message, .. } = result else {
        panic!("{result:?}");
    };
    assert!(message.contains("200 MiB"), "{message}");
    nothing_left(dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_cut_off_trial_left_is_removed_at_the_start() {
    let dir = TempDir::new("trial-crash");
    let mock = Mock::start().await;
    let left = dir.path().join("trial").join("data");
    fs::create_dir_all(&left).unwrap();
    let file = left.join("secret");
    fs::write(&file, "content").unwrap();
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();
    hangar_backup_agent::Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(dir.path())
    .unwrap();
    let agent = Agent::start(settings(dir.path()));
    until(&mock, "the agent asks", |state| state.polls > 0).await;
    agent.stop().await.unwrap();
    nothing_left(dir.path());
}

fn refused(result: CommandResult) -> String {
    match result {
        CommandResult::Failed { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

/// A folder counts as nothing toward the limit, but what is in it would be written.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_is_no_file_of_a_trial() {
    let dir = TempDir::new("trial-folder");
    let mock = Mock::start().await;
    // A file at the device, a folder in the list.
    file(&mock, &dir, "x", b"");
    let inside = listed(&mock, &path(&dir, "x/a"), b"first");
    let list = vec![folder(&path(&dir, "x")), inside];
    let message = refused(tried(&dir, &mock, &[path(&dir, "x")], vec![list]).await);
    assert!(message.contains("files only"), "{message}");
    nothing_left(dir.path());
}

/// Named as a whole it would pass for nothing, and 280 MiB would be written.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_folder_is_not_written_by_naming_it() {
    let dir = TempDir::new("trial-large-folder");
    let mock = Mock::start().await;
    file(&mock, &dir, "x", b"");
    let mut list = vec![folder(&path(&dir, "x"))];
    let len = 4 * 1024 * 1024;
    for n in 0..7 {
        let name = path(&dir, &format!("x/{n}"));
        let mut entry = listed(&mock, &name, name.as_bytes());
        if let EntryKind::File { size, chunks } = &mut entry.kind {
            *chunks = vec![
                ChunkRef {
                    id: chunks[0].id,
                    len
                };
                10
            ];
            *size = 10 * u64::from(len);
        }
        list.push(entry);
    }
    let message = refused(tried(&dir, &mock, &[path(&dir, "x")], vec![list]).await);
    assert!(message.contains("files only"), "{message}");
    nothing_left(dir.path());
}

/// What was checked against the limits is what gets written.
#[tokio::test(flavor = "multi_thread")]
async fn the_list_is_read_once() {
    let dir = TempDir::new("trial-once");
    let mock = Mock::start().await;
    let list = vec![
        folder(&dir.protocol("data")),
        file(&mock, &dir, "a", b"first"),
    ];
    let result = tried(&dir, &mock, &[path(&dir, "a")], vec![list]).await;
    assert!(
        matches!(result, CommandResult::Restored { files: 1, .. }),
        "{result:?}"
    );
    // The page and the empty one after it.
    assert_eq!(mock.state().restore_page_asks, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_climbs_is_refused() {
    let dir = TempDir::new("trial-climb");
    let mock = Mock::start().await;
    let climbing = path(&dir, "../../secret");
    let list = vec![
        folder(&dir.protocol("data")),
        listed(&mock, &climbing, b"first"),
    ];
    let message = refused(tried(&dir, &mock, &[climbing], vec![list]).await);
    assert!(message.contains("not a path"), "{message}");
    nothing_left(dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_that_does_not_add_up_is_refused() {
    let dir = TempDir::new("trial-sizes");
    let mock = Mock::start().await;
    let mut entry = file(&mock, &dir, "a", b"first");
    if let EntryKind::File { size, .. } = &mut entry.kind {
        *size = 1;
    }
    let list = vec![folder(&dir.protocol("data")), entry];
    let message = refused(tried(&dir, &mock, &[path(&dir, "a")], vec![list]).await);
    assert!(message.contains("not in order"), "{message}");
    nothing_left(dir.path());
}

/// Longer than the system takes: nothing of it could be read back or removed by its name.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_path_too_long_is_refused_and_the_next_trial_works() {
    let dir = TempDir::new("trial-long");
    let mock = Mock::start().await;
    // The device can read the original, but not a copy of it below the folder for trials.
    let longest = if cfg!(target_os = "macos") {
        1023
    } else {
        4095
    };
    let left = longest - path(&dir, "").len() - 20;
    let long = format!("{}/", "n".repeat(200)).repeat(left / 201);
    let long = format!("{long}{}", "a".repeat(left % 201 + 1));
    let list = vec![file(&mock, &dir, &long, b"deep")];
    let long = path(&dir, &long);
    let message = refused(tried(&dir, &mock, &[long], vec![list]).await);
    assert!(message.contains("too long"), "{message}");
    nothing_left(dir.path());
    let list = vec![file(&mock, &dir, "a", b"first")];
    let result = tried(&dir, &mock, &[path(&dir, "a")], vec![list]).await;
    assert!(
        matches!(result, CommandResult::Restored { files: 1, .. }),
        "{result:?}"
    );
}

/// Few bytes, but every level costs something to make and to remove.
#[tokio::test(flavor = "multi_thread")]
async fn a_path_too_deep_is_refused_and_the_next_trial_works() {
    let dir = TempDir::new("trial-deep-path");
    let mock = Mock::start().await;
    let deep = format!("/data{}/a", "/d".repeat(1900));
    let list = vec![listed(&mock, &deep, b"deep")];
    let message = refused(tried(&dir, &mock, &[deep], vec![list]).await);
    assert!(message.contains("too deeply"), "{message}");
    nothing_left(dir.path());
    let list = vec![file(&mock, &dir, "a", b"first")];
    let result = tried(&dir, &mock, &[path(&dir, "a")], vec![list]).await;
    assert!(
        matches!(result, CommandResult::Restored { files: 1, .. }),
        "{result:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deep_rest_is_removed_at_the_start() {
    let dir = TempDir::new("trial-deep-rest");
    let mock = Mock::start().await;
    support::make_deep(&dir.path().join("trial"), 1900);
    hangar_backup_agent::Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(dir.path())
    .unwrap();
    let agent = Agent::start(settings(dir.path()));
    until(&mock, "the agent asks", |state| state.polls > 0).await;
    agent.stop().await.unwrap();
    nothing_left(dir.path());
}

/// Backed up by the agent, ordered and counted by the real server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_orders_a_trial_and_takes_its_answer() {
    let dir = TempDir::new("trial-real");
    let source = dir.path().join("source");
    fs::create_dir_all(source.join("sub")).unwrap();
    for (name, size) in [("a.bin", 0), ("b.bin", 9), ("sub/c.bin", 6_000_000)] {
        fs::write(source.join(name), support::pseudo(size, 5)).unwrap();
    }
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    fs::write(source.join("changed.bin"), support::pseudo(500, 6)).unwrap();
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.back_up(job).await;
    fs::write(source.join("changed.bin"), support::pseudo(500, 7)).unwrap();
    let ordered = server
        .app
        .commands
        .order_trial(&server.app.store, job, now_ms())
        .await
        .unwrap();
    server.app.changes.send_replace(());
    let result = server.answer(ordered.id).await;
    let CommandResult::Restored {
        files,
        failed,
        bytes,
        warnings,
        ..
    } = result
    else {
        panic!("{result:?}");
    };
    // The server tries no empty file, and none that the device does not have any more.
    assert_eq!((files, failed, bytes), (2, 0, 6_000_009), "{warnings:?}");
    nothing_left(&dir.path().join("agent"));
    agent.stop().await.unwrap();
    server.stop().await;
}

/// The server gives out nothing the device has not shown to have.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_has_changed_since_is_passed_over() {
    let dir = TempDir::new("trial-changed");
    let mock = Mock::start().await;
    let names = ["grown", "other", "gone", "a", "b"];
    let list: Vec<Entry> = names
        .iter()
        .map(|name| file(&mock, &dir, name, name.as_bytes()))
        .collect();
    let list = [vec![folder(&dir.protocol("data"))], list].concat();
    let data = dir.path().join("data");
    fs::write(data.join("grown"), "grown by much").unwrap();
    fs::write(data.join("other"), "OTHER").unwrap();
    fs::remove_file(data.join("gone")).unwrap();
    mock.state().proof_checks = 2;
    mock.state().revision = 1;
    mock.state().takes_reasons = true;
    let paths = names.map(|name| path(&dir, name));
    let result = tried(&dir, &mock, &paths, vec![list.clone()]).await;
    let is_good = matches!(
        result,
        CommandResult::Restored {
            files: 2,
            failed: 0,
            ..
        }
    );
    assert!(is_good, "{result:?}");
    // Of another size or gone: nothing to show.
    let shown = [(1, false), (3, true), (4, true)];
    let shown = shown.map(|(at, right)| (paths[at].clone(), right));
    assert_eq!(mock.state().shown, shown);

    // Every one: what an extortion program leaves behind. That is no trial.
    mock.state().shown.clear();
    for name in ["a", "b"] {
        fs::write(data.join(name), "X").unwrap();
    }
    let result = tried(&dir, &mock, &paths, vec![list]).await;
    let CommandResult::Failed { reason, .. } = result else {
        panic!("{result:?}");
    };
    assert_eq!(reason.unwrap().code, reason::TRIAL_UNPROVEN);
    nothing_left(dir.path());
}

/// A link in the place of the file could lead to one that only the agent may read.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_link_shows_nothing() {
    let dir = TempDir::new("trial-link");
    let mock = Mock::start().await;
    let list = vec![folder(&dir.protocol("data")), file(&mock, &dir, "a", b"a")];
    let data = dir.path().join("data");
    fs::rename(data.join("a"), data.join("b")).unwrap();
    std::os::unix::fs::symlink("b", data.join("a")).unwrap();
    refused(tried(&dir, &mock, &[path(&dir, "a")], vec![list]).await);
    assert!(mock.state().shown.is_empty());
}
