//! Whole runs with programs before and after the backup, against the stand-in for the server.

mod support;

use std::fs;
use std::path::Path;

use hangar_backup_agent::Access;
use hangar_backup_protocol::agent::{Action, Command, CommandResult, DeviceToken};
use hangar_backup_protocol::{EntryKind, Hooks, RunState};
use support::{entries, job, restore, run_command, settings, until, Agent, Mock, TempDir, TOKEN};

/// Writes the program into the hook folder and returns its name.
fn hook(config: &Path, name: &str, windows: &str, unix: &str) -> String {
    let folder = config.join("hooks");
    fs::create_dir_all(&folder).unwrap();
    let (name, text) = match cfg!(windows) {
        true => (format!("{name}.ps1"), windows.to_owned()),
        false => (format!("{name}.sh"), format!("#!/bin/sh\n{unix}\n")),
    };
    fs::write(folder.join(&name), text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for (path, mode) in [(folder.clone(), 0o700), (folder.join(&name), 0o700)] {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    name
}

/// A connected device with one job of the folder `data`, whose hooks are what `hooks` puts there;
/// the agent runs it once.
async fn run(
    name: &str,
    hooks: impl FnOnce(&Path, &Path) -> Hooks,
) -> (TempDir, TempDir, Mock, Agent) {
    let data = TempDir::new(&format!("hooks-{name}-data"));
    fs::create_dir(data.path().join("data")).unwrap();
    fs::write(data.path().join("data/a.txt"), "hello").unwrap();
    let config = TempDir::new(&format!("hooks-{name}-config"));
    let mock = Mock::start().await;
    Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(config.path())
    .unwrap();
    // The rules of the folder first, so what is put into it gets them.
    let settings = settings(config.path());
    let mut job = job(3, vec![data.protocol("data")], &[]);
    job.settings.hooks = Some(hooks(config.path(), data.path()));
    {
        let mut state = mock.state();
        state.revision = 1;
        state.jobs = vec![job];
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(settings);
    (data, config, mock, agent)
}

/// Appends a line to the file `log` beside the data.
fn note(config: &Path, data: &Path, name: &str, exit: u8) -> String {
    let log = data.join("log");
    let log = log.to_str().unwrap().trim_start_matches(r"\\?\");
    hook(
        config,
        name,
        &format!("Add-Content '{log}' \"{name} $env:HANGAR_BACKUP_JOB $env:HANGAR_BACKUP_RESULT\"; exit {exit}"),
        &format!("echo \"{name} $HANGAR_BACKUP_JOB $HANGAR_BACKUP_RESULT\" >> '{log}'; exit {exit}"),
    )
}

fn log(data: &TempDir) -> Vec<String> {
    let text = fs::read_to_string(data.path().join("log")).unwrap_or_default();
    text.lines()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

#[tokio::test]
async fn the_program_before_runs_first_and_what_it_leaves_is_backed_up() {
    let (data, _config, mock, agent) = run("both", |config, data| {
        let dump = data.join("data/dump.sql");
        let dump = dump.to_str().unwrap().trim_start_matches(r"\\?\");
        let before = hook(
            config,
            "dump",
            &format!("Set-Content -Path '{dump}' -Value 'rows' -NoNewline"),
            &format!("printf rows > '{dump}'"),
        );
        Hooks {
            before: Some(before),
            after: Some(note(config, data, "after", 0)),
        }
    })
    .await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Succeeded, "{:?}", finish.message);
    assert_eq!(log(&data), ["after test succeeded"]);
    let dump = entries(&state)
        .into_iter()
        .find(|entry| entry.path.ends_with("/data/dump.sql"))
        .expect("the dump is backed up");
    assert!(matches!(dump.kind, EntryKind::File { .. }));
    assert_eq!(restore(&state, &dump), b"rows");
}

#[tokio::test]
async fn a_failed_program_before_fails_the_run_and_the_one_after_still_runs() {
    let (data, _config, mock, agent) = run("before-fails", |config, data| Hooks {
        before: Some(note(config, data, "before", 3)),
        after: Some(note(config, data, "after", 0)),
    })
    .await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    assert_eq!(
        finish.message.as_deref(),
        Some("The program before the backup failed: it ended with exit code 3.")
    );
    assert!(state.pages.is_empty() && state.chunks.is_empty());
    assert_eq!(log(&data), ["before test", "after test failed"]);
}

#[tokio::test]
async fn a_failed_program_after_is_a_warning() {
    let (_data, _config, mock, agent) = run("after-fails", |config, data| Hooks {
        before: None,
        after: Some(note(config, data, "after", 1)),
    })
    .await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Warnings);
    assert_eq!(finish.warnings.len(), 1);
    assert!(finish.warnings[0].path.contains("/hooks/after."));
    assert!(finish.warnings[0].message.contains("exit code 1"));
    assert_eq!(finish.stats.files_skipped, 0);
}

/// While it runs the server hears of the run; a cancel ends it.
#[tokio::test]
async fn a_long_program_keeps_the_run_alive_and_ends_with_a_cancel() {
    let (data, _config, mock, agent) = run("cancel", |config, data| Hooks {
        before: Some(hook(config, "wait", "Start-Sleep 600", "exec sleep 600")),
        after: Some(note(config, data, "after", 0)),
    })
    .await;
    until(&mock, "signs of life", |s| s.progress.len() > 3).await;
    mock.state().cancel = true;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    assert_eq!(
        mock.state().finish.as_ref().unwrap().state,
        RunState::Cancelled
    );
    assert_eq!(log(&data), ["after test cancelled"]);
}

#[tokio::test]
async fn the_server_is_told_the_programs_of_the_folder() {
    let (_data, _config, mock, agent) = run("list", |config, data| {
        note(config, data, "one", 0);
        Hooks::default()
    })
    .await;
    mock.state().commands.push(Command {
        id: 12,
        action: Action::ListHooks,
    });
    until(&mock, "list", |s| s.results.iter().any(|(id, _)| *id == 12)).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let (_, result) = state.results.iter().find(|(id, _)| *id == 12).unwrap();
    let CommandResult::Browsed { entries, .. } = result else {
        panic!("{result:?}");
    };
    assert!(entries[0].is_folder && entries[0].path.ends_with("/hooks"));
    assert!(entries[1].name.starts_with("one."));
    assert_eq!(entries.len(), 2);
}
