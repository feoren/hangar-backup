//! A whole run against a stand-in for the server: connects over HTTP on this computer, reads a
//! folder, uploads, finishes. The tree lives in `tests/.tmp/`.

mod support;

use std::fs;
use std::time::Duration;

use fastcdc::v2020::{Normalization, StreamCDC};
use hangar_backup_agent::{Access, ServiceError};
use hangar_backup_protocol::agent::{Action, Command, CommandResult, DeviceToken};
use hangar_backup_protocol::{
    compare_paths, EntryKind, RunState, MAX_CHUNK_BYTES, MIN_CHUNK_BYTES, TARGET_CHUNK_BYTES,
};
use support::{
    entries, job, pseudo, restore, run_command, settings, until, Agent, Mock, TempDir, TOKEN,
};

/// A tree with a large file (several chunks), a copy of it, small files and something to exclude.
fn tree(dir: &TempDir) {
    let root = dir.path().join("data");
    fs::create_dir_all(root.join("docs/deep")).unwrap();
    fs::create_dir_all(root.join("cache")).unwrap();
    fs::create_dir_all(root.join("empty")).unwrap();
    let big = pseudo(5 * 1024 * 1024 + 123, 1);
    fs::write(root.join("big.bin"), &big).unwrap();
    fs::write(root.join("docs/big-copy.bin"), &big).unwrap();
    fs::write(root.join("docs/a.txt"), "hello").unwrap();
    fs::write(root.join("docs/deep/b.txt"), "world").unwrap();
    fs::write(root.join("zero"), "").unwrap();
    fs::write(root.join("cache/x"), "junk").unwrap();
    fs::write(root.join("scratch.tmp"), "junk").unwrap();
}

/// A device that is connected, a server with one job and an order to run it; the agent is not
/// started yet.
async fn prepare(
    name: &str,
    paths: impl FnOnce(&TempDir) -> Vec<String>,
    excludes: &[&str],
) -> (TempDir, TempDir, Mock) {
    let data = TempDir::new(&format!("{name}-data"));
    tree(&data);
    let config = TempDir::new(&format!("{name}-config"));
    let mock = Mock::start().await;
    {
        let mut state = mock.state();
        state.revision = 1;
        state.jobs = vec![job(3, paths(&data), excludes)];
        state.commands = vec![run_command(11, 3)];
    }
    Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(config.path())
    .unwrap();
    (data, config, mock)
}

async fn setup(
    name: &str,
    paths: impl FnOnce(&TempDir) -> Vec<String>,
    excludes: &[&str],
) -> (TempDir, TempDir, Mock, Agent) {
    let (data, config, mock) = prepare(name, paths, excludes).await;
    let agent = Agent::start(settings(config.path()));
    (data, config, mock, agent)
}

fn root(data: &TempDir) -> Vec<String> {
    vec![data.protocol("data")]
}

#[tokio::test]
async fn a_full_run_uploads_everything_and_restores() {
    let (data, _config, mock, agent) = setup("full", root, &["cache", "*.tmp"]).await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();

    let state = mock.state();
    assert!(state.violations.is_empty(), "{:?}", state.violations);
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Succeeded);
    assert!(finish.warnings.is_empty());
    assert_eq!(finish.pages as usize, state.pages.len());
    assert_eq!(state.starts.len(), 1);
    assert_eq!(state.starts[0].job_id, 3);
    assert_eq!(state.results, [(11, CommandResult::Done)]);

    let all = entries(&state);
    let paths: Vec<_> = all.iter().map(|e| e.path.as_str()).collect();
    let base = data.protocol("data");
    let expected: Vec<String> = [
        "",
        "/big.bin",
        "/docs",
        "/docs/a.txt",
        "/docs/big-copy.bin",
        "/docs/deep",
        "/docs/deep/b.txt",
        "/empty",
        "/zero",
    ]
    .iter()
    .map(|rest| format!("{base}{rest}"))
    .collect();
    assert_eq!(paths, expected);
    assert!(paths
        .windows(2)
        .all(|pair| compare_paths(pair[0], pair[1]).is_lt()));

    // What a restore would write back is what was there.
    let mut files = 0;
    for entry in &all {
        entry.validate().unwrap();
        if let EntryKind::File { size, .. } = &entry.kind {
            let original = fs::read(hangar_backup_agent::paths::to_system(&entry.path)).unwrap();
            assert_eq!(restore(&state, entry), original, "{}", entry.path);
            assert_eq!(*size, original.len() as u64);
            files += 1;
        }
    }
    assert_eq!(files, 5);
    // Cut where the server's seed says, and not where another seed would.
    let big = fs::read(data.path().join("data/big.bin")).unwrap();
    let cut = |seed| {
        StreamCDC::with_level_and_seed(
            &big[..],
            MIN_CHUNK_BYTES as usize,
            TARGET_CHUNK_BYTES as usize,
            MAX_CHUNK_BYTES as usize,
            Normalization::Level1,
            seed,
        )
        .map(|chunk| chunk.unwrap().length as u32)
        .collect::<Vec<_>>()
    };
    let sent = all.iter().find(|e| e.path.ends_with("/big.bin")).unwrap();
    let EntryKind::File { chunks, .. } = &sent.kind else {
        panic!("not a file");
    };
    let lens: Vec<u32> = chunks.iter().map(|chunk| chunk.len).collect();
    assert_eq!(lens, cut(support::SEED));
    assert_ne!(lens, cut(0));
    // The copy of the big file is the same chunks, stored once.
    let stored: usize = state.chunks.values().map(Vec::len).sum();
    assert!(stored < 6 * 1024 * 1024 + 100);
    assert_eq!(finish.stats.files, 5);
    assert_eq!(finish.stats.folders, 4);
    assert_eq!(finish.stats.bytes_uploaded as usize, stored);
    assert_eq!(finish.stats.bytes, 2 * (5 * 1024 * 1024 + 123) + 10);
}

#[tokio::test]
async fn an_upload_that_loses_its_connection_is_repeated() {
    let (_data, _config, mock, agent) = setup("drop", root, &["cache", "*.tmp"]).await;
    mock.state().drop_next_put = true;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert_eq!(state.finish.as_ref().unwrap().state, RunState::Succeeded);
    assert!(state.put_attempts as usize > state.chunks.len());
}

#[tokio::test]
async fn server_errors_and_throttling_are_retried() {
    let (_data, _config, mock, agent) = setup("busy", root, &["cache", "*.tmp"]).await;
    mock.state().put_error = Some((503, 2));
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    {
        let state = mock.state();
        assert_eq!(state.finish.as_ref().unwrap().state, RunState::Succeeded);
        assert!(state.put_attempts as usize >= state.chunks.len() + 2);
    }

    let (_data, _config, mock, agent) = setup("throttled", root, &["cache", "*.tmp"]).await;
    mock.state().put_error = Some((429, 3));
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    assert_eq!(
        mock.state().finish.as_ref().unwrap().state,
        RunState::Succeeded
    );
}

#[tokio::test]
async fn a_full_server_disk_ends_the_run_as_failed() {
    let (_data, _config, mock, agent) = setup("disk", root, &["cache", "*.tmp"]).await;
    mock.state().put_error = Some((507, u32::MAX));
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    assert!(finish.message.as_deref().unwrap().contains("disk is full"));
    // Not repeated for minutes: one try, then the end.
    assert!(state.put_attempts <= 8);
}

#[tokio::test]
async fn emptied_folders_are_no_backup_and_named_as_such() {
    let empty = |data: &TempDir| vec![data.protocol("data/empty")];
    let gone = |data: &TempDir| vec![data.protocol("data/empty"), data.protocol("data/none")];
    for (name, paths, said) in [
        (
            "emptied",
            empty as fn(&TempDir) -> Vec<String>,
            "Every folder of the job is empty",
        ),
        ("emptied-gone", gone, "None of the paths of the job"),
    ] {
        let (_data, _config, mock, agent) = setup(name, paths, &[]).await;
        until(&mock, "finish", |s| s.finish.is_some()).await;
        agent.stop().await.unwrap();
        let state = mock.state();
        let finish = state.finish.as_ref().unwrap();
        assert_eq!(finish.state, RunState::Failed);
        assert!(finish.message.as_deref().unwrap().starts_with(said));
    }
}

#[tokio::test]
async fn the_admin_can_cancel_a_run() {
    let (_data, _config, mock, agent) = setup("cancel", root, &["cache", "*.tmp"]).await;
    {
        let mut state = mock.state();
        state.cancel = true;
        state.missing_delay = Duration::from_millis(400);
    }
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert_eq!(state.finish.as_ref().unwrap().state, RunState::Cancelled);
    assert!(!state.progress.is_empty());
}

#[tokio::test]
async fn stopping_the_agent_ends_a_running_backup_as_failed() {
    let (_data, _config, mock, agent) = setup("stop", root, &["cache", "*.tmp"]).await;
    mock.state().missing_delay = Duration::from_secs(30);
    until(&mock, "start", |s| !s.starts.is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    assert_eq!(finish.message.as_deref(), Some("The agent was stopped."));
}

#[tokio::test]
async fn progress_comes_while_chunks_are_uploading() {
    let (_data, _config, mock, agent) = setup("progress", root, &["cache", "*.tmp"]).await;
    mock.state().missing_delay = Duration::from_millis(300);
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert!(state.progress.len() >= 3, "{}", state.progress.len());
    assert!(state.progress.iter().any(|p| p.current_path.is_some()));
}

#[tokio::test]
async fn a_run_without_any_readable_path_has_failed() {
    let (_data, _config, mock, agent) = setup(
        "nowhere",
        |data| vec![data.protocol("gone"), data.protocol("also/gone")],
        &[],
    )
    .await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    assert_eq!(finish.stats.files_skipped, 2);
    assert_eq!(finish.warnings.len(), 2);
    assert!(finish.message.is_some());
    assert!(state.pages.is_empty());
}

#[tokio::test]
async fn one_missing_path_among_readable_ones_is_a_warning() {
    let (_data, _config, mock, agent) = setup(
        "partial",
        |data| vec![data.protocol("data/docs"), data.protocol("gone")],
        &[],
    )
    .await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Warnings);
    assert_eq!(finish.warnings.len(), 1);
    assert!(finish.warnings[0].path.ends_with("/gone"));
    assert_eq!(finish.stats.files_skipped, 1);
    assert!(!state.pages.is_empty());
}

#[tokio::test]
async fn reasons_go_to_a_server_that_takes_them_and_to_no_other() {
    for takes in [false, true] {
        let (_data, config, mock) = prepare(
            "reasons",
            |data| vec![data.protocol("data/docs"), data.protocol("gone")],
            &[],
        )
        .await;
        mock.state().takes_reasons = takes;
        let agent = Agent::start(settings(config.path()));
        until(&mock, "finish", |s| s.finish.is_some()).await;
        agent.stop().await.unwrap();
        let state = mock.state();
        let warning = &state.finish.as_ref().unwrap().warnings[0];
        let code = warning.reason.as_ref().map(|reason| reason.code.as_str());
        assert_eq!(code, takes.then_some("path_missing"), "{warning:?}");
    }
}

/// A copy of another user's registry must not stay when the agent was killed over it.
#[tokio::test]
async fn a_copy_of_a_registry_left_behind_is_removed_at_the_start() {
    let (_data, config, _mock, agent) = setup("left-hive", root, &[]).await;
    agent.stop().await.unwrap();
    let left = config.path().join("hive-4242-0");
    fs::create_dir(&left).unwrap();
    fs::write(left.join("NTUSER.DAT"), b"theirs").unwrap();
    let agent = Agent::start(settings(config.path()));
    for _ in 0..200 {
        if !left.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.stop().await.unwrap();
    assert!(!left.exists());
}

#[tokio::test]
async fn folders_that_are_never_told_end_as_failed() {
    let hooks = hangar_backup_agent::testing::Hooks::take();
    hooks.slow_listing(Duration::from_secs(3));
    let (_data, _config, mock, agent) = setup("slow-folders", root, &[]).await;
    let listing = |id| Command {
        id,
        action: Action::ListFolders,
    };
    mock.state().commands = vec![listing(21), listing(22)];
    until(&mock, "both answers", |s| s.results.len() >= 2).await;
    agent.stop().await.unwrap();
    for (_, result) in &mock.state().results {
        assert!(matches!(result, CommandResult::Failed { .. }), "{result:?}");
    }
}

#[tokio::test]
async fn unknown_jobs_and_folders_to_list_are_answered() {
    let (_data, _config, mock, agent) = setup("commands", root, &["cache", "*.tmp"]).await;
    {
        let mut state = mock.state();
        state.commands = vec![
            run_command(1, 99),
            Command {
                id: 2,
                action: Action::Browse { path: None },
            },
        ];
    }
    until(&mock, "results", |s| s.results.len() == 2).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert!(state.starts.is_empty());
    for (id, result) in &state.results {
        match id {
            1 => assert!(matches!(result, CommandResult::Failed { .. })),
            _ => assert!(matches!(result, CommandResult::Browsed { .. })),
        }
    }
}

#[tokio::test]
async fn a_removed_device_ends_the_agent_with_an_error() {
    let config = TempDir::new("removed-config");
    let mock = Mock::start().await;
    Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken("another-token".into()),
    }
    .save(config.path())
    .unwrap();
    let mut agent = Agent::start(settings(config.path()));
    let result = agent.ended().await;
    assert!(matches!(
        result,
        Err(ServiceError::Api(hangar_backup_agent::ApiError::Removed))
    ));
}

#[tokio::test]
async fn an_agent_that_is_not_connected_says_so() {
    let config = TempDir::new("unconnected");
    let mut agent = Agent::start(settings(config.path()));
    assert!(matches!(agent.ended().await, Err(ServiceError::Access(_))));
}

#[tokio::test]
async fn a_command_that_comes_again_starts_no_second_run_and_polls_are_spaced() {
    let (_data, _config, mock, agent) = setup("again", root, &["cache", "*.tmp"]).await;
    mock.state().keep_commands = true;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert_eq!(state.starts.len(), 1);
    // The same command on every poll, and still only one poll in the minimal gap.
    assert!(state.results.len() >= 3, "{}", state.results.len());
    assert!(state.polls < 150, "{} polls", state.polls);
}

#[tokio::test]
async fn a_401_that_is_not_the_servers_token_error_is_no_removal() {
    let (_data, config, mock) = prepare("proxy", root, &["cache", "*.tmp"]).await;
    mock.state().poll_proxy_401 = true;
    let mut agent = Agent::start(settings(config.path()));
    until(&mock, "polls", |s| s.polls >= 4).await;
    assert!(mock.state().starts.is_empty());
    mock.state().poll_proxy_401 = false;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    // Still there: it did not end by itself.
    let ended = tokio::time::timeout(Duration::from_millis(100), agent.ended()).await;
    assert!(ended.is_err());
    agent.stop().await.unwrap();
}

#[tokio::test]
async fn an_end_the_server_refuses_is_replaced_by_a_failed_one() {
    let (_data, _config, mock, agent) = setup("refused", root, &["cache", "*.tmp"]).await;
    mock.state().finish_error = Some((422, 1));
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    assert!(finish
        .message
        .as_deref()
        .unwrap()
        .contains("did not accept"));
    assert_eq!(state.finish_attempts, 2);
}

#[tokio::test]
async fn stopping_the_agent_cuts_short_an_end_that_waits_for_the_server() {
    let (_data, config, mock) = prepare("slowend", root, &["cache", "*.tmp"]).await;
    let mut settings = settings(config.path());
    settings.timing.request_limit = Duration::from_secs(120);
    mock.state().finish_error = Some((503, u32::MAX));
    let agent = Agent::start(settings);
    until(&mock, "first end", |s| s.finish_attempts >= 2).await;
    let started = std::time::Instant::now();
    agent.stop().await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn two_agents_with_the_same_folder_do_not_run_together() {
    let (_data, config, mock) = prepare("lock", root, &["cache", "*.tmp"]).await;
    let first = Agent::start(settings(config.path()));
    until(&mock, "first agent", |s| s.polls >= 1).await;
    let mut second = Agent::start(settings(config.path()));
    assert!(matches!(second.ended().await, Err(ServiceError::Running)));
    first.stop().await.unwrap();
    // The lock goes with the agent.
    let third = Agent::start(settings(config.path()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    third.stop().await.unwrap();
}

#[tokio::test]
async fn an_excluded_only_path_has_failed() {
    let (_data, _config, mock, agent) = setup("allexcluded", root, &["data"]).await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    assert_eq!(finish.warnings.len(), 1);
}

#[tokio::test]
async fn a_run_that_breaks_off_starts_again_once_the_server_answers() {
    let (_data, config, mock) = prepare("again-after-break", root, &["cache", "*.tmp"]).await;
    let mut settings = settings(config.path());
    settings.timing.request_limit = Duration::from_millis(200);
    mock.state().put_error = Some((503, u32::MAX));
    let agent = Agent::start(settings);
    until(&mock, "first end", |s| s.finish.is_some()).await;
    {
        let mut state = mock.state();
        assert_eq!(state.finish.take().unwrap().state, RunState::Failed);
        state.put_error = None;
        state.pages.clear();
    }
    let succeeded = |s: &support::State| {
        let finish = s.finish.as_ref();
        finish.is_some_and(|finish| finish.state == RunState::Succeeded)
    };
    until(&mock, "second end", succeeded).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert_eq!(state.starts[0].after, None);
    assert_eq!(state.starts[1].after, Some(1), "the run that broke off");
    assert_eq!(state.results.len(), 1, "one order");
}

#[tokio::test]
async fn a_run_that_keeps_breaking_off_is_given_up() {
    let (_data, config, mock) = prepare("given-up", root, &["cache", "*.tmp"]).await;
    let mut settings = settings(config.path());
    settings.timing.request_limit = Duration::from_millis(50);
    mock.state().put_error = Some((503, u32::MAX));
    let agent = Agent::start(settings);
    until(&mock, "last end", |s| s.finish_attempts >= 5).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    agent.stop().await.unwrap();
    assert_eq!(mock.state().starts.len(), 5);
}

#[tokio::test]
async fn two_kinds_of_the_same_job_are_two_orders() {
    use hangar_backup_protocol::BackupKind;
    let (_data, _config, mock, agent) = setup("two-kinds", root, &["cache", "*.tmp"]).await;
    let order = |id, kind| Command {
        id,
        action: Action::RunJob { job_id: 3, kind },
    };
    mock.state().commands = vec![
        order(21, BackupKind::Incremental),
        order(22, BackupKind::Full),
    ];
    until(&mock, "both", |s| {
        let kinds: Vec<_> = s.starts.iter().map(|start| start.kind).collect();
        kinds.contains(&BackupKind::Full) && kinds.contains(&BackupKind::Incremental)
    })
    .await;
    agent.stop().await.unwrap();
}

#[tokio::test]
async fn a_backup_withdrawn_while_it_waits_does_not_begin() {
    let (_data, config, mock) = prepare("withdrawn", root, &["cache", "*.tmp"]).await;
    mock.state().result_error = Some((409, 1));
    mock.state().commands.push(run_command(12, 3));
    let agent = Agent::start(settings(config.path()));
    until(&mock, "the other one", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert_eq!(state.starts.len(), 1);
    assert!(state.results.contains(&(12, CommandResult::Done)));
}

#[tokio::test]
async fn the_server_hears_that_a_backup_waits_for_another_one() {
    let (_data, config, mock) = prepare("waits", root, &["cache", "*.tmp"]).await;
    {
        let mut state = mock.state();
        let mut second = state.jobs[0].clone();
        second.id = 4;
        state.jobs.push(second);
        state.commands.push(run_command(12, 4));
        state.missing_delay = Duration::from_millis(500);
    }
    let agent = Agent::start(settings(config.path()));
    until(&mock, "the second is told", |s| {
        s.polls_working.iter().any(|working| working == "[12]")
    })
    .await;
    assert_eq!(mock.state().results, [(11, CommandResult::Done)]);
    mock.state().missing_delay = Duration::ZERO;
    until(&mock, "both", |s| s.starts.len() == 2).await;
    agent.stop().await.unwrap();
    assert_eq!(mock.state().results.len(), 2);
}

/// What an agent finds that was cut off: the note of the run it was at.
async fn note_left(broken: u32, origin: Option<&str>, jobs: bool) -> Mock {
    let (_data, config, mock) =
        prepare("note-left", |data| vec![data.protocol("data/docs")], &[]).await;
    if !jobs {
        mock.state().jobs.clear();
    }
    let access = Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    };
    let origin = origin.map_or_else(|| access.origin(), str::to_owned);
    let note = format!("{{\"origin\":\"{origin}\",\"job_id\":3,\"kind\":\"full\",\"trigger\":\"manual\",\"until\":null,\"after\":null,\"broken\":{broken},\"hand\":false,\"run_id\":1}}");
    mock.state().commands.clear();
    fs::write(config.path().join("running.json"), note).unwrap();
    let agent = Agent::start(settings(config.path()));
    tokio::time::sleep(Duration::from_secs(2)).await;
    agent.stop().await.unwrap();
    mock
}

#[tokio::test]
async fn a_backup_that_was_cut_off_is_told_and_goes_on_only_when_it_should() {
    let mock = note_left(0, None, true).await;
    {
        let state = mock.state();
        let first = &state.finishes[0];
        assert_eq!(first.state, RunState::Failed, "the old run is told");
        assert_eq!(first.reason, None);
        assert_eq!(state.starts.len(), 1);
        assert_eq!(state.starts[0].after, Some(1), "it goes on where it was");
    }
    let gone = note_left(0, None, false).await;
    assert_eq!(gone.state().starts.len(), 0, "the job is gone");
    let other = note_left(0, Some("somebody-else"), true).await;
    assert_eq!(other.state().starts.len(), 0, "another server's note");
    assert!(other.state().finishes.is_empty(), "another server's run");
    let spent = note_left(4, None, true).await;
    assert_eq!(spent.state().starts.len(), 0, "it broke off too often");
}

/// The schedule looks at the battery only after a while; what waited for the start must not use that.
#[tokio::test]
async fn what_waited_for_the_start_waits_for_the_mains_too() {
    let hooks = hangar_backup_agent::testing::Hooks::take();
    for (left, on_battery) in [
        ("running.json", true),
        ("later.json", true),
        ("later.json", false),
    ] {
        hooks.on_battery(on_battery);
        let (_data, config, mock) =
            prepare("battery-start", |data| vec![data.protocol("data")], &[]).await;
        let origin = format!("\"origin\":\"{}\"", {
            let access = Access {
                address: mock.address.clone(),
                fingerprint: None,
                device_id: 7,
                token: DeviceToken(TOKEN.into()),
            };
            access.origin()
        });
        let note = format!("{{{origin},\"job_id\":3,\"kind\":\"full\",\"trigger\":\"schedule\",\"until\":null,\"after\":null,\"broken\":0,\"hand\":false,\"run_id\":null}}");
        let text = match left {
            "later.json" => format!("[{note}]"),
            _ => note,
        };
        fs::write(config.path().join(left), text).unwrap();
        {
            let mut state = mock.state();
            state.commands.clear();
            state.limits.wait_on_battery = true;
        }
        let mut settings = settings(config.path());
        settings.timing.schedule_interval = Duration::from_secs(60);
        let agent = Agent::start(settings);
        tokio::time::sleep(Duration::from_secs(2)).await;
        let starts = mock.state().starts.len();
        agent.stop().await.unwrap();
        assert_eq!(starts, usize::from(!on_battery), "{left} {on_battery}");
    }
}

/// A path of the job that is not there was not lost during the backup.
#[tokio::test]
async fn a_path_of_the_job_that_is_not_there_has_a_reason_of_its_own() {
    let (_data, config, mock) =
        prepare("missing-path", |data| vec![data.protocol("gone")], &[]).await;
    mock.state().takes_reasons = true;
    let agent = Agent::start(settings(config.path()));
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let warning = &state.finish.as_ref().unwrap().warnings[0];
    assert_eq!(warning.reason.as_ref().unwrap().code, "path_missing");
}

/// A thread behind a dead drive must not end all asking; more than two are not left there.
#[tokio::test]
async fn one_hanging_question_for_folders_does_not_end_the_next() {
    let hooks = hangar_backup_agent::testing::Hooks::take();
    let (_data, _config, mock, agent) = setup("hanging-folders", root, &[]).await;
    let mut failed = Vec::new();
    for (id, slow) in [(21, true), (22, false), (23, true), (24, false)] {
        hooks.slow_listing(Duration::from_secs(if slow { 6 } else { 0 }));
        mock.state().commands = vec![Command {
            id,
            action: Action::ListFolders,
        }];
        let count = failed.len() + 1;
        until(&mock, "the answer", |s| s.results.len() >= count).await;
        let answer = mock.state().results[count - 1].1.clone();
        failed.push(matches!(answer, CommandResult::Failed { .. }));
    }
    agent.stop().await.unwrap();
    assert_eq!(failed, [true, false, true, true]);
}

/// Saves the access of a device the server does not know.
fn unknown_device(config: &TempDir, mock: &Mock) {
    Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken("another-token".into()),
    }
    .save(config.path())
    .unwrap();
}

/// What the system is told decides whether it starts the service again: only a stop that was asked
/// for, and a computer that is not yet connected, end well.
#[tokio::test]
async fn the_service_of_a_removed_device_waits_and_ends_with_an_error() {
    let config = TempDir::new("service-removed");
    let mock = Mock::start().await;
    unknown_device(&config, &mock);
    let mut settings = settings(config.path());
    settings.timing.removed_wait = Duration::from_millis(500);
    let begun = std::time::Instant::now();
    let ended = hangar_backup_agent::run_for_system(&settings, std::future::pending::<()>()).await;
    assert!(
        matches!(
            ended,
            Err(ServiceError::Api(hangar_backup_agent::ApiError::Removed))
        ),
        "{ended:?}"
    );
    assert!(begun.elapsed() >= Duration::from_millis(500));
}

#[tokio::test]
async fn a_service_that_is_stopped_or_not_yet_connected_ends_well() {
    let config = TempDir::new("service-ends-well");
    let unconnected =
        hangar_backup_agent::run_for_system(&settings(config.path()), std::future::pending::<()>())
            .await;
    assert!(unconnected.is_ok(), "{unconnected:?}");
    // Stopped while it waits to ask again for a removed device.
    let mock = Mock::start().await;
    unknown_device(&config, &mock);
    let mut settings = settings(config.path());
    settings.timing.removed_wait = Duration::from_secs(600);
    let stop = tokio::time::sleep(Duration::from_millis(500));
    let stopped = tokio::time::timeout(
        Duration::from_secs(30),
        hangar_backup_agent::run_for_system(&settings, stop),
    )
    .await
    .unwrap();
    assert!(stopped.is_ok(), "{stopped:?}");
}

#[tokio::test]
async fn a_server_that_is_gone_is_told_to_the_icon_as_lost() {
    let config = TempDir::new("service-lost");
    Access {
        address: "http://127.0.0.1:1".into(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(config.path())
    .unwrap();
    let mut settings = settings(config.path());
    settings.timing.unreachable_after = Duration::from_millis(300);
    let agent = Agent::start(settings);
    let link = || hangar_backup_agent::read_journal(config.path()).map(|journal| journal.link);
    for _ in 0..600 {
        if link() == Some(hangar_backup_agent::Link::Lost) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(link(), Some(hangar_backup_agent::Link::Lost));
    agent.stop().await.unwrap();
    assert_eq!(link(), Some(hangar_backup_agent::Link::Unknown));
}

/// An agent that has lost a part would look alive and back up nothing: it ends with an error, so
/// the system starts it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_part_that_panics_ends_the_agent_with_an_error() {
    for part in ["polling", "backups", "schedule", "pauses", "icon channel"] {
        let config = TempDir::new("broken-part");
        let mock = Mock::start().await;
        Access {
            address: mock.address.clone(),
            fingerprint: None,
            device_id: 7,
            token: DeviceToken(TOKEN.into()),
        }
        .save(config.path())
        .unwrap();
        let settings = settings(config.path());
        hangar_backup_agent::testing::break_part(&settings.dir, part);
        let ended = tokio::time::timeout(
            Duration::from_secs(20),
            hangar_backup_agent::run_for_system(&settings, std::future::pending::<()>()),
        )
        .await
        .unwrap_or_else(|_| panic!("the agent goes on without {part}"));
        assert!(
            matches!(ended, Err(ServiceError::Broke(found)) if found == part),
            "{part}: {ended:?}"
        );
    }
}

/// More files than one question to the server holds.
#[tokio::test]
async fn the_same_content_in_many_files_is_sent_once() {
    let (data, config, mock) = prepare("same-content", root, &[]).await;
    for n in 0..200 {
        fs::write(
            data.path().join(format!("data/{n}.same")),
            b"the same everywhere",
        )
        .unwrap();
    }
    let agent = Agent::start(settings(config.path()));
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    assert_eq!(state.finish.as_ref().unwrap().state, RunState::Succeeded);
    assert_eq!(state.put_attempts as usize, state.chunks.len());
}
