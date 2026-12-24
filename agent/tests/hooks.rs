//! Whole runs with programs before and after the backup, against the stand-in for the server.

mod support;

use std::fs;
use std::path::Path;

use hangar_backup_agent::{write_template, Access, Template};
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

/// What the agent notes before it runs the program before: the one after is owed until it ended
/// well, also when the agent was killed or the computer lost its power in between.
#[tokio::test]
async fn a_program_after_that_is_still_owed_runs_at_the_next_start() {
    for exit in [0, 1] {
        let data = TempDir::new("hooks-owed-data");
        let config = TempDir::new("hooks-owed-config");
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
        let after = note(config.path(), data.path(), "after", exit);
        let owed = config.path().join("after.json");
        let note = format!("[{{\"program\":\"{after}\",\"job\":\"test\"}}]");
        fs::write(&owed, note).unwrap();
        let agent = Agent::start(settings);
        for _ in 0..600 {
            if !log(&data).is_empty() && (exit != 0 || !owed.exists()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        agent.stop().await.unwrap();
        assert_eq!(log(&data), ["after test failed"]);
        assert_eq!(owed.exists(), exit != 0, "owed until it ends well");
    }
}

/// The program after of one job is owed; a backup of another one must not strike it off.
#[tokio::test]
async fn a_backup_of_another_job_leaves_what_is_owed() {
    let data = TempDir::new("hooks-two-data");
    fs::create_dir(data.path().join("data")).unwrap();
    fs::write(data.path().join("data/a.txt"), "hello").unwrap();
    let config = TempDir::new("hooks-two-config");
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
    let first = note(config.path(), data.path(), "first", 1);
    let second = note(config.path(), data.path(), "second", 0);
    let owed = config.path().join("after.json");
    fs::write(
        &owed,
        format!("[{{\"program\":\"{first}\",\"job\":\"other\"}}]"),
    )
    .unwrap();
    let mut job = job(3, vec![data.protocol("data")], &[]);
    job.settings.hooks = Some(Hooks {
        before: None,
        after: Some(second),
    });
    {
        let mut state = mock.state();
        state.revision = 1;
        state.jobs = vec![job];
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(settings);
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let ran = log(&data);
    assert!(
        ran.contains(&"second test warnings".to_owned()),
        "{ran:?} {:?}",
        mock.state().finish
    );
    let left = fs::read_to_string(&owed).unwrap_or_default();
    assert!(left.contains(&first), "struck off: {left:?}");
}

/// Runs the Docker programs as they are written, against containers of this test's own, which it
/// removes again. Needs a Docker that has the image `alpine:3`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Docker"]
async fn the_docker_programs_stop_own_containers_and_start_them_again() {
    use std::process::Command;

    fn docker(args: &[&str]) -> String {
        let done = Command::new("docker").args(args).output().unwrap();
        assert!(done.status.success(), "docker {args:?}");
        String::from_utf8(done.stdout).unwrap().trim().to_owned()
    }
    /// Removes the containers of the test, and no other, however it ends.
    struct Own([String; 2]);
    impl Drop for Own {
        fn drop(&mut self) {
            for name in &self.0 {
                let _ = Command::new("docker").args(["rm", "-f", name]).output();
            }
        }
    }
    let running = |name: &str| docker(&["inspect", "--format", "{{.State.Running}}", name]);
    let own = Own(["a", "b"].map(|end| format!("hb-agent-test-{}-{end}", std::process::id())));
    let [first, second] = &own.0;
    for name in &own.0 {
        docker(&["run", "-d", "--name", name, "alpine:3", "sleep", "600"]);
    }
    // One that stood still before stays so.
    docker(&["stop", "-t", "0", second]);

    let (data, config, mock, agent) = run("docker", |config, data| {
        let written = write_template(config, Template::Docker).unwrap();
        let script = fs::read_to_string(&written.before).unwrap();
        let script = match cfg!(windows) {
            true => script.replace(
                "$containers = @()",
                &format!("$containers = @('{first}', '{second}')"),
            ),
            false => script.replace(
                "containers=\"\"\n",
                &format!("containers=\"{first} {second}\"\n"),
            ),
        };
        fs::write(&written.before, script).unwrap();
        // The Docker of a test computer may be one user's own, which the programs never run.
        #[cfg(windows)]
        for path in [&written.before, &written.after] {
            let script = fs::read_to_string(path).unwrap();
            let guard = "if (-not $docker) { exit 7 }";
            assert!(script.contains(guard));
            fs::write(path, script.replace(guard, "$docker = 'docker'")).unwrap();
        }
        // Looks at the container between the two, as the backup does.
        let seen = data.join("seen");
        let seen = seen.to_str().unwrap().trim_start_matches(r"\\?\");
        let stopped = hook(
            config,
            "stopped",
            &format!("powershell -NoProfile -File \"$PSScriptRoot\\docker-before.ps1\"; if ($LASTEXITCODE -ne 0) {{ exit 1 }}; docker inspect --format '{{{{.State.Running}}}}' {first} | Set-Content '{seen}'"),
            &format!("\"$(dirname \"$0\")/docker-before.sh\" && docker inspect --format '{{{{.State.Running}}}}' {first} > '{seen}'"),
        );
        Hooks {
            before: Some(stopped),
            after: written.after.file_name().map(|name| name.to_string_lossy().into_owned()),
        }
    })
    .await;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Succeeded, "{finish:?}");
    let seen = fs::read_to_string(data.path().join("seen")).unwrap();
    assert_eq!(seen.trim(), "false", "it stood still during the backup");
    assert_eq!(running(first), "true");
    assert_eq!(running(second), "false");
    assert!(!config.path().join("docker-stopped.txt").exists());
}

/// A connected device with one job of one file, not yet started.
async fn bare(name: &str) -> (TempDir, TempDir, Mock) {
    let data = TempDir::new(&format!("hooks-{name}-data"));
    fs::write(data.path().join("a.txt"), "hello").unwrap();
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
    {
        let mut state = mock.state();
        state.revision = 1;
        state.takes_reasons = true;
        state.jobs = vec![job(3, vec![data.protocol("a.txt")], &[])];
        state.commands = vec![run_command(11, 3)];
    }
    (data, config, mock)
}

fn owes(config: &TempDir, program: &str) {
    let note = format!("[{{\"program\":\"{program}\",\"job\":\"other\"}}]");
    fs::write(config.path().join("after.json"), note).unwrap();
}

fn codes(finish: &hangar_backup_protocol::agent::FinishRun) -> Vec<(String, Option<String>)> {
    let reasons = finish.warnings.iter().filter_map(|w| w.reason.clone());
    reasons.map(|r| (r.code, r.detail)).collect()
}

/// What is owed is told with the next backup, also when the program is gone meanwhile; then it
/// is forgotten.
#[tokio::test]
async fn a_program_still_owed_is_told_with_the_next_backup() {
    let (_data, config, mock) = bare("told").await;
    let settings = settings(config.path());
    owes(&config, "gone.ps1");
    let agent = Agent::start(settings);
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Warnings, "{finish:?}");
    let told = ("hook_after_owed".to_owned(), Some("gone.ps1".to_owned()));
    assert_eq!(codes(finish), [told]);
    assert!(!config.path().join("after.json").exists(), "told once");
}

#[tokio::test]
async fn a_hanging_owed_program_holds_up_no_order_for_long() {
    let (_data, config, mock) = bare("hanging").await;
    let mut settings = settings(config.path());
    // Time enough for PowerShell to start while the other tests keep the computer busy: it was
    // ended before its first line within 5 seconds, and the next try comes much later.
    settings.timing.owed_limit = std::time::Duration::from_secs(12);
    let started = config.path().join("started");
    let marker = started
        .to_str()
        .unwrap()
        .trim_start_matches(r"\\?\")
        .to_owned();
    let slow = hook(
        config.path(),
        "slow",
        &format!("Set-Content '{marker}' x; Start-Sleep 120"),
        &format!("echo x > '{marker}'; sleep 120"),
    );
    owes(&config, &slow);
    // The order comes while the program hangs.
    let commands = std::mem::take(&mut mock.state().commands);
    let agent = Agent::start(settings);
    for _ in 0..600 {
        if started.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(started.exists(), "the owed program did not start");
    let begun = std::time::Instant::now();
    mock.state().commands = commands;
    until(&mock, "finish", |s| s.finish.is_some()).await;
    let waited = begun.elapsed();
    agent.stop().await.unwrap();
    assert!(waited < std::time::Duration::from_secs(60), "{waited:?}");
}

/// An order that is there goes first; the owed program follows.
#[tokio::test]
async fn an_order_is_served_before_the_owed_program() {
    let (data, config, mock) = bare("first").await;
    let settings = settings(config.path());
    let seen = data.path().join("log");
    let after = note(config.path(), data.path(), "owed", 0);
    owes(&config, &after);
    let agent = Agent::start(settings);
    until(&mock, "finish", |s| s.finish.is_some()).await;
    let told = codes(mock.state().finish.as_ref().unwrap());
    for _ in 0..200 {
        if seen.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    agent.stop().await.unwrap();
    assert_eq!(told.len(), 1, "the backup ran while it was still owed");
    assert_eq!(log(&data), ["owed other failed"]);
}

/// A retry tells the program how the backup ended, and it stays owed until it ran well.
#[tokio::test]
async fn an_owed_program_is_told_how_the_backup_ended() {
    let (data, config, mock) = bare("result").await;
    let settings_of = settings(config.path());
    let block = data.path().join("block");
    fs::write(&block, "").unwrap();
    let plain = |path: &Path| {
        let text = path.to_str().unwrap();
        text.trim_start_matches(r"\\?\").to_owned()
    };
    let (seen, blocked) = (plain(&data.path().join("log")), plain(&block));
    let after = hook(
        config.path(),
        "after",
        &format!("Add-Content '{seen}' $env:HANGAR_BACKUP_RESULT; if (Test-Path '{blocked}') {{ exit 1 }}"),
        &format!("echo \"$HANGAR_BACKUP_RESULT\" >> '{seen}'; [ ! -e '{blocked}' ]"),
    );
    mock.state().jobs[0].settings.hooks = Some(Hooks {
        before: None,
        after: Some(after.clone()),
    });
    let agent = Agent::start(settings_of);
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let owed = fs::read_to_string(config.path().join("after.json")).unwrap_or_default();
    assert!(
        owed.contains(&after),
        "a failed program stays owed: {owed:?}"
    );
    fs::remove_file(&block).unwrap();
    let agent = Agent::start(settings(config.path()));
    for _ in 0..200 {
        if !config.path().join("after.json").exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    agent.stop().await.unwrap();
    assert_eq!(log(&data), ["succeeded", "succeeded"]);
}

/// Before anything is stopped it is noted what has to start again.
#[tokio::test]
async fn the_program_after_is_noted_before_the_one_before_runs() {
    let (data, config, mock) = bare("noted").await;
    let settings_of = settings(config.path());
    let plain = |path: &Path| {
        let text = path.to_str().unwrap();
        text.trim_start_matches(r"\\?\").to_owned()
    };
    let note_of = plain(&config.path().join("after.json"));
    let seen = plain(&data.path().join("seen"));
    let before = hook(
        config.path(),
        "look",
        &format!("Copy-Item -LiteralPath '{note_of}' '{seen}'"),
        &format!("cp '{note_of}' '{seen}'"),
    );
    let after = note(config.path(), data.path(), "after", 0);
    mock.state().jobs[0].settings.hooks = Some(Hooks {
        before: Some(before),
        after: Some(after.clone()),
    });
    let agent = Agent::start(settings_of);
    until(&mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let noted = fs::read_to_string(data.path().join("seen")).unwrap_or_default();
    assert!(noted.contains(&after), "{noted:?}");
}
