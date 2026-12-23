//! A trial restore: a few files into a folder of the agent's own, compared and removed again.

mod support;

use std::fs;
use std::path::Path;

use hangar_backup_protocol::agent::{Action, Command, CommandResult, DeviceToken, Platform};
use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind};
use support::real::{now_ms, Server};
use support::{settings, until, Agent, Mock, TempDir, TOKEN};

/// A file of the snapshot and its content, from a Linux device.
fn file(mock: &Mock, path: &str, content: &[u8]) -> Entry {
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
    paths: &[&str],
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
        state.commands = vec![Command {
            id: 9,
            action: Action::TryRestore {
                snapshot_id: 1,
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                platform: Platform::Linux,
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
        folder("/data"),
        file(&mock, "/data/a", b"first"),
        file(&mock, "/data/b", b"second file"),
    ];
    let result = tried(&dir, &mock, &["/data/a", "/data/b"], vec![list]).await;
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
        folder("/data"),
        file(&mock, "/data/a", b"first"),
        file(&mock, "/data/b", b"second file"),
    ];
    mock.state()
        .swapped
        .insert(ChunkId::of(b"second file"), b"SECOND FILE".to_vec());
    let paths = ["/data/a", "/data/b", "/data/gone"];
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
    assert_eq!(named, ["/data/b", "/data/gone"]);
    nothing_left(dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn more_than_a_trial_takes_is_refused() {
    let dir = TempDir::new("trial-many");
    let mock = Mock::start().await;
    let names: Vec<String> = (0..6).map(|n| format!("/data/{n}")).collect();
    let mut list = vec![folder("/data")];
    list.extend(names.iter().map(|name| file(&mock, name, name.as_bytes())));
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    let result = tried(&dir, &mock, &paths, vec![list]).await;
    assert!(matches!(result, CommandResult::Failed { .. }), "{result:?}");
    nothing_left(dir.path());
}

/// Two files of 101 MiB together are over the limit; one alone of any size is not.
#[tokio::test(flavor = "multi_thread")]
async fn too_much_data_in_several_files_is_refused() {
    let dir = TempDir::new("trial-large");
    let mock = Mock::start().await;
    let mut list = vec![folder("/data")];
    for name in ["/data/a", "/data/b"] {
        let mut entry = file(&mock, name, name.as_bytes());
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
    let result = tried(&dir, &mock, &["/data/a", "/data/b"], vec![list]).await;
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
    let list = vec![folder("/data"), file(&mock, "/data/a", b"first")];
    let message = refused(tried(&dir, &mock, &["/data"], vec![list]).await);
    assert!(message.contains("files only"), "{message}");
    nothing_left(dir.path());
}

/// Named as a whole it would pass for nothing, and 280 MiB would be written.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_folder_is_not_written_by_naming_it() {
    let dir = TempDir::new("trial-large-folder");
    let mock = Mock::start().await;
    let mut list = vec![folder("/data")];
    let len = 4 * 1024 * 1024;
    for n in 0..7 {
        let name = format!("/data/{n}");
        let mut entry = file(&mock, &name, name.as_bytes());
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
    let message = refused(tried(&dir, &mock, &["/data"], vec![list]).await);
    assert!(message.contains("files only"), "{message}");
    nothing_left(dir.path());
}

/// What was checked against the limits is what gets written.
#[tokio::test(flavor = "multi_thread")]
async fn the_list_is_read_once() {
    let dir = TempDir::new("trial-once");
    let mock = Mock::start().await;
    let list = vec![folder("/data"), file(&mock, "/data/a", b"first")];
    let result = tried(&dir, &mock, &["/data/a"], vec![list]).await;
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
    let climbing = "/data/../../secret";
    let list = vec![folder("/data"), file(&mock, climbing, b"first")];
    let message = refused(tried(&dir, &mock, &[climbing], vec![list]).await);
    assert!(message.contains("not a path"), "{message}");
    nothing_left(dir.path());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_that_does_not_add_up_is_refused() {
    let dir = TempDir::new("trial-sizes");
    let mock = Mock::start().await;
    let mut entry = file(&mock, "/data/a", b"first");
    if let EntryKind::File { size, .. } = &mut entry.kind {
        *size = 1;
    }
    let list = vec![folder("/data"), entry];
    let message = refused(tried(&dir, &mock, &["/data/a"], vec![list]).await);
    assert!(message.contains("not in order"), "{message}");
    nothing_left(dir.path());
}

/// Longer than the system takes: nothing of it could be read back or removed by its name.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_path_too_long_is_refused_and_the_next_trial_works() {
    let dir = TempDir::new("trial-long");
    let mock = Mock::start().await;
    let long = format!("/data{}/a", format!("/{}", "n".repeat(200)).repeat(24));
    let list = vec![file(&mock, &long, b"deep")];
    let message = refused(tried(&dir, &mock, &[&long], vec![list]).await);
    assert!(message.contains("too long"), "{message}");
    nothing_left(dir.path());
    let list = vec![file(&mock, "/data/a", b"first")];
    let result = tried(&dir, &mock, &["/data/a"], vec![list]).await;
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
    let list = vec![file(&mock, &deep, b"deep")];
    let message = refused(tried(&dir, &mock, &[&deep], vec![list]).await);
    assert!(message.contains("too deeply"), "{message}");
    nothing_left(dir.path());
    let list = vec![file(&mock, "/data/a", b"first")];
    let result = tried(&dir, &mock, &["/data/a"], vec![list]).await;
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
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.back_up(job).await;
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
    // The server tries no empty file.
    assert_eq!((files, failed, bytes), (2, 0, 6_000_009), "{warnings:?}");
    nothing_left(&dir.path().join("agent"));
    agent.stop().await.unwrap();
    server.stop().await;
}
