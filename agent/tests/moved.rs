//! A restore that puts one folder of the backup under another name and everything else back where
//! it came from, as for a new computer with another user name.

mod support;

use std::collections::BTreeMap;
use std::fs;

use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, DeviceToken, Existing, Platform, RestoreOrder, RestoreTarget,
};
use hangar_backup_protocol::ease::{MoveRequest, MovedFolder};
use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind, Warning};
use support::real::{make_tree, now_ms, on_disk, Server};
use support::{settings, until, Agent, Mock, TempDir, TOKEN};

const WHEN: i64 = 1_500_000_000_123_456_700;

fn here() -> Platform {
    match std::env::consts::OS {
        "windows" => Platform::Windows,
        "macos" => Platform::Macos,
        _ => Platform::Linux,
    }
}

fn entry(path: &str, kind: EntryKind, mode: u32) -> Entry {
    Entry {
        path: path.into(),
        kind,
        modified_ns: WHEN,
        changed_ns: None,
        mode: (!cfg!(windows)).then_some(mode),
        uid: None,
        gid: None,
        readonly: false,
        hidden: false,
        system: false,
    }
}

fn folder(path: &str) -> Entry {
    entry(path, EntryKind::Directory, 0o755)
}

fn file(mock: &Mock, path: &str, content: &[u8]) -> Entry {
    let id = ChunkId::of(content);
    mock.state().chunks.insert(id, content.to_vec());
    let kind = EntryKind::File {
        size: content.len() as u64,
        chunks: vec![ChunkRef {
            id,
            len: u32::try_from(content.len()).unwrap(),
        }],
    };
    entry(path, kind, 0o644)
}

fn test_dir(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    // Below the test folders everybody may write, which a restore would name.
    #[cfg(windows)]
    support::close_to_others(dir.path());
    dir
}

struct Done {
    files: u64,
    failed: u64,
    warnings: Vec<Warning>,
}

async fn order(
    dir: &TempDir,
    mock: &Mock,
    from: &str,
    to: &str,
    existing: Existing,
    list: Vec<Entry>,
) -> CommandResult {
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
    {
        let mut state = mock.state();
        state.restore_pages = vec![list];
        state.commands = vec![Command {
            id: 9,
            action: Action::Restore(RestoreOrder {
                snapshot_id: 1,
                paths: Vec::new(),
                target: RestoreTarget::Moved {
                    from: from.into(),
                    to: to.into(),
                },
                existing,
                platform: here(),
                same_device: false,
                copy_suffix: None,
                no_links: false,
            }),
        }];
    }
    let agent = Agent::start(settings(&data));
    until(mock, "the restore is answered", |state| {
        !state.results.is_empty()
    })
    .await;
    agent.stop().await.unwrap();
    assert!(mock.state().violations.is_empty());
    mock.state().results.remove(0).1
}

fn done(result: CommandResult) -> Done {
    match result {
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

fn holds(dir: &TempDir, path: &str, content: &str) {
    let path = dir.path().join(path);
    assert_eq!(fs::read_to_string(&path).unwrap(), content, "{path:?}");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let since = modified.duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(
        since.as_nanos(),
        u128::from(WHEN.unsigned_abs()),
        "{path:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_whole_names_in_the_folder_are_moved() {
    let dir = test_dir("moved-names");
    let mock = Mock::start().await;
    let at = |path: &str| dir.protocol(path);
    let list = vec![
        folder(&at("users")),
        folder(&at("users/anna")),
        folder(&at("users/anna/docs")),
        file(&mock, &at("users/anna/docs/a"), b"mine"),
        folder(&at("users/annabell")),
        file(&mock, &at("users/annabell/b"), b"hers"),
        file(&mock, &at("users/z"), b"shared"),
    ];
    // Windows does not tell the two writings apart.
    let from = match cfg!(windows) {
        true => at("USERS/Anna"),
        false => at("users/anna"),
    };
    let to = at("elsewhere/neu");
    let result = done(order(&dir, &mock, &from, &to, Existing::Keep, list).await);
    assert_eq!(
        (result.files, result.failed),
        (3, 0),
        "{:?}",
        result.warnings
    );
    holds(&dir, "elsewhere/neu/docs/a", "mine");
    holds(&dir, "users/annabell/b", "hers");
    holds(&dir, "users/z", "shared");
    assert!(!dir.path().join("users/anna").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_drive_moves_into_a_folder_elsewhere() {
    let dir = test_dir("moved-drive");
    let mock = Mock::start().await;
    // Neither exists here, so nothing of this computer is at stake.
    let (from, data) = match cfg!(windows) {
        true => ("Q:", "Q:/data".to_owned()),
        false => ("/", "/hangar-backup-test-nowhere".to_owned()),
    };
    let list = vec![
        folder(&data),
        file(&mock, &format!("{data}/a"), b"from the old drive"),
    ];
    let to = dir.protocol("new");
    let result = done(order(&dir, &mock, from, &to, Existing::Keep, list).await);
    assert_eq!(
        (result.files, result.failed),
        (1, 0),
        "{:?}",
        result.warnings
    );
    let name = data.rsplit('/').next().unwrap();
    holds(&dir, &format!("new/{name}/a"), "from the old drive");
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_that_are_no_paths_of_this_device_write_nothing() {
    let dir = test_dir("moved-bad");
    let good = dir.protocol("new");
    let old = dir.protocol("old");
    let foreign = if cfg!(windows) { "/home/a" } else { "C:/a" };
    let climbing = dir.protocol("new/../x");
    for (from, to) in [
        ("old", good.as_str()),
        (old.as_str(), "new"),
        (old.as_str(), climbing.as_str()),
        (foreign, good.as_str()),
        (old.as_str(), foreign),
    ] {
        let mock = Mock::start().await;
        let list = vec![folder(&old), file(&mock, &format!("{old}/a"), b"x")];
        let result = order(&dir, &mock, from, to, Existing::Keep, list).await;
        assert!(
            matches!(result, CommandResult::Failed { .. }),
            "{from} {to}: {result:?}"
        );
        assert!(!dir.path().join("new").exists() && !dir.path().join("old").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_new_place_is_not_one_of_the_agents_own() {
    let dir = test_dir("moved-own");
    let mock = Mock::start().await;
    let old = dir.protocol("old");
    let list = vec![folder(&old), file(&mock, &format!("{old}/a"), b"x")];
    let to = dir.protocol("agent/hooks");
    let result = done(order(&dir, &mock, &old, &to, Existing::Overwrite, list).await);
    assert_eq!(result.files, 0, "{:?}", result.warnings);
    assert!(result.failed > 0);
    assert!(!dir.path().join("agent/hooks/a").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_at_the_new_place_leads_nowhere() {
    let dir = test_dir("moved-link");
    let mock = Mock::start().await;
    let (new, outside) = (dir.path().join("new"), dir.path().join("outside"));
    fs::create_dir_all(&new).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let link = new.join("docs");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(windows)]
    {
        let plain = |path: &std::path::Path| path.to_str().unwrap().replace(r"\\?\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(&link), &plain(&outside)])
            .output()
            .unwrap();
        assert!(made.status.success());
    }
    let old = dir.protocol("old");
    let list = vec![
        folder(&old),
        folder(&format!("{old}/docs")),
        file(&mock, &format!("{old}/docs/a"), b"x"),
    ];
    let to = dir.protocol("new");
    let result = done(order(&dir, &mock, &old, &to, Existing::Overwrite, list).await);
    assert_eq!(result.files, 0, "{:?}", result.warnings);
    assert!(result.failed > 0);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

/// The second would replace the first, or pass for restored because it is there.
#[tokio::test(flavor = "multi_thread")]
async fn two_files_of_the_backup_never_become_one() {
    for existing in [Existing::Overwrite, Existing::Keep] {
        let dir = test_dir("moved-meet");
        let mock = Mock::start().await;
        let at = |path: &str| dir.protocol(path);
        let list = vec![
            folder(&at("old")),
            file(&mock, &at("old/a"), b"moved"),
            folder(&at("other")),
            file(&mock, &at("other/a"), b"in place"),
        ];
        let result = done(order(&dir, &mock, &at("old"), &at("other"), existing, list).await);
        assert_eq!(
            (result.files, result.failed),
            (1, 1),
            "{:?}",
            result.warnings
        );
        assert_eq!(result.warnings[0].path, at("other/a"));
        holds(&dir, "other/a", "moved");
    }
}

/// Folders fail on both ways, one inside the other: what lies below each fails, the rest comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_fails_inside_a_failed_one_leaves_the_list_in_order() {
    let dir = test_dir("moved-blocked");
    let mock = Mock::start().await;
    let at = |path: &str| dir.protocol(path);
    for folder in ["base", "new"] {
        fs::create_dir_all(dir.path().join(folder)).unwrap();
    }
    fs::write(dir.path().join("base/home"), "a file").unwrap();
    fs::write(dir.path().join("new/docs"), "a file").unwrap();
    let list = vec![
        folder(&at("base")),
        folder(&at("base/home")),
        folder(&at("base/home/anna")),
        folder(&at("base/home/anna/docs")),
        file(&mock, &at("base/home/anna/docs/a"), b"a"),
        file(&mock, &at("base/home/anna/kept"), b"kept"),
        file(&mock, &at("base/home/zed"), b"zed"),
        file(&mock, &at("base/last"), b"last"),
    ];
    let (from, to) = (at("base/home/anna"), at("new"));
    let result = done(order(&dir, &mock, &from, &to, Existing::Keep, list).await);
    assert_eq!(
        (result.files, result.failed),
        (2, 4),
        "{:?}",
        result.warnings
    );
    holds(&dir, "new/kept", "kept");
    holds(&dir, "base/last", "last");
}

/// Whoever gets the new home has to reach it: what was made above it is named.
#[tokio::test(flavor = "multi_thread")]
async fn folders_made_above_a_new_home_are_named() {
    let dir = test_dir("moved-above");
    let mock = Mock::start().await;
    let old = dir.protocol("old");
    let list = vec![folder(&old), file(&mock, &format!("{old}/a"), b"x")];
    let to = dir.protocol("x/y/new");
    let result = done(order(&dir, &mock, &old, &to, Existing::Keep, list).await);
    assert_eq!(
        (result.files, result.failed),
        (1, 0),
        "{:?}",
        result.warnings
    );
    let named = |warning: &Warning| warning.message.contains("A folder above this was missing");
    assert!(result.warnings.iter().any(named), "{:?}", result.warnings);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_new_place_that_everyone_may_open_is_named() {
    let dir = test_dir("moved-exposed");
    let mock = Mock::start().await;
    let new = dir.path().join("new");
    fs::create_dir_all(&new).unwrap();
    support::open_to_others(&new);
    fs::create_dir(new.join("sub")).unwrap();
    let old = dir.protocol("old");
    let list = vec![
        folder(&old),
        file(&mock, &format!("{old}/a"), b"x"),
        folder(&format!("{old}/sub")),
        file(&mock, &format!("{old}/sub/b"), b"y"),
    ];
    let to = dir.protocol("new");
    let result = done(order(&dir, &mock, &old, &to, Existing::Keep, list).await);
    assert_eq!(
        (result.files, result.failed),
        (2, 0),
        "{:?}",
        result.warnings
    );
    // Once, and of the folder that was chosen.
    let named: Vec<_> = result
        .warnings
        .iter()
        .filter(|warning| warning.message.contains("everyone who can sign in"))
        .map(|warning| warning.path.clone())
        .collect();
    assert_eq!(named, [dir.protocol("new")], "{:?}", result.warnings);
}

/// With the real server: the jobs of one computer move to another, under a new folder name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_computer_gets_its_files_under_the_new_name() {
    let dir = test_dir("moved-real");
    let source = dir.path().join("source");
    make_tree(&source.join("anna"));
    fs::create_dir_all(source.join("annabell")).unwrap();
    fs::write(source.join("annabell/c"), b"hers").unwrap();
    let things = |path: &str| {
        let mut things = BTreeMap::new();
        on_disk(&dir.path().join(path), "", &mut things);
        things
    };
    let (mine, hers) = (things("source/anna"), things("source/annabell"));

    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let old = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.back_up(job).await;
    old.stop().await.unwrap();
    fs::remove_dir_all(&source).unwrap();

    let second = dir.path().join("second");
    server.connect(&second).await;
    let new = Agent::start(settings(&second.join("agent")));
    let devices = server.app.devices.list(0).await.unwrap();
    let (from, to_device) = (devices[0].id, devices[1].id);
    let request = MoveRequest {
        to_device,
        jobs: vec![job],
        folder: Some(MovedFolder {
            from: dir.protocol("source/anna"),
            to: dir.protocol("source/neu"),
        }),
        restore: true,
        request_id: "moved-test-request-1".into(),
    };
    let mut asked = 0;
    let moved = loop {
        let ordered =
            server
                .app
                .commands
                .move_jobs(&server.app.store, from, request.clone(), now_ms());
        match ordered.await {
            Ok(moved) => break moved,
            // Until its first poll the server does not know what the new agent can do.
            Err(error) => assert!(asked < 100, "{error}"),
        }
        asked += 1;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    server.app.changes.send_replace(());
    let result = done(server.answer(moved.restores[0]).await);
    assert_eq!(result.failed, 0, "{:?}", result.warnings);
    assert_eq!(things("source/neu"), mine);
    assert_eq!(things("source/annabell"), hers);
    assert!(!source.join("anna").exists());

    new.stop().await.unwrap();
    server.stop().await;
}
