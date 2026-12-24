//! Pausing the backups of a computer, whole runs against the stand-in for the server: held between
//! two parts and gone on with, ended and made after the pause, and paused with the icon.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use hangar_backup_agent::{
    ask_for_backup, ask_for_pause, read_journal, Access, Asked, Journal, PauseFor, Settings,
};
use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, DeviceToken, Existing, Platform, RestoreOrder, RestoreTarget,
};
use hangar_backup_protocol::ease::{Pause, PauseRequest, PausedBy};
use hangar_backup_protocol::image::Block;
use hangar_backup_protocol::{Hooks, ImageSettings, RunState};
use support::real::{on_disk, Thing};
use support::{
    entries, job, pseudo, restore, run_command, settings, until, Agent, Mock, TempDir, TOKEN,
};

/// The reader holds 32 MiB at most, so it stands in the middle of this file while the run is held.
const BIG: usize = 40 * 1024 * 1024;

struct Setup {
    data: TempDir,
    config: TempDir,
    mock: Mock,
    settings: Settings,
}

/// A connected device with one job of the folder `data` that `make` fills, on a server that knows
/// of pauses.
async fn setup(name: &str, make: impl FnOnce(&Path)) -> Setup {
    let data = TempDir::new(&format!("pause-{name}-data"));
    let source = data.path().join("data");
    fs::create_dir(&source).unwrap();
    // As a folder of an administrator: a restore into one that everybody may change names that.
    #[cfg(windows)]
    support::close_to_others(&source);
    make(&source);
    let config = TempDir::new(&format!("pause-{name}-config"));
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
    {
        let mut state = mock.state();
        state.revision = 1;
        state.jobs = vec![job(3, vec![data.protocol("data")], &[])];
        state.takes_pause = true;
        state.takes_reasons = true;
    }
    Setup {
        data,
        config,
        mock,
        settings,
    }
}

fn small(source: &Path) {
    fs::create_dir(source.join("sub")).unwrap();
    fs::write(source.join("sub/n.txt"), "nested").unwrap();
    fs::write(source.join("sub/empty"), "").unwrap();
    fs::write(source.join("z.txt"), "before the pause").unwrap();
}

fn big(source: &Path) {
    small(source);
    fs::write(source.join("a.bin"), pseudo(BIG, 1)).unwrap();
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn by_the_admin(minutes: Option<i64>) -> Pause {
    let now = now_ms();
    Pause {
        since_ms: now,
        until_ms: minutes.map(|minutes| now + minutes * 60_000),
        by: PausedBy::Admin,
    }
}

/// The server pauses or ends the pause, and tells it with a new revision.
fn set_pause(mock: &Mock, pause: Option<Pause>) {
    let mut state = mock.state();
    state.pause = pause;
    state.revision += 1;
}

fn held(mock: &Mock) -> bool {
    mock.state().progress.last().is_some_and(|last| last.held)
}

async fn journal(dir: &Path, what: &str, done: impl Fn(&Journal) -> bool) -> Journal {
    for _ in 0..600 {
        if let Some(journal) = read_journal(dir).filter(|journal| done(journal)) {
            return journal;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timeout waiting for the journal: {what}");
}

async fn pause_here(dir: &Path, pause: Option<PauseFor>) -> Asked {
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || ask_for_pause(&dir, pause))
        .await
        .unwrap()
        .unwrap()
}

/// Waits for the channel: an agent that has just started may not have opened it yet.
async fn start_here(dir: &Path) -> Asked {
    for _ in 0..200 {
        let dir = dir.to_owned();
        let asked = tokio::task::spawn_blocking(move || ask_for_backup(&dir, 3)).await;
        match asked.unwrap() {
            // The jobs are not there before the server has answered.
            Ok(Asked::Unknown) | Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            Ok(asked) => return asked,
        }
    }
    panic!("the agent does not answer");
}

/// What the agent is asked to write back: everything of the snapshot the mock holds, into the
/// folder `back`.
fn order_restore(setup: &Setup, command: i64) {
    let mut state = setup.mock.state();
    state.restore_pages = state
        .pages
        .iter()
        .map(|page| page.entries.clone())
        .collect();
    state.commands.push(Command {
        id: command,
        action: Action::Restore(RestoreOrder {
            snapshot_id: 1,
            paths: Vec::new(),
            target: RestoreTarget::Folder {
                path: setup.data.protocol("back"),
            },
            existing: Existing::Keep,
            platform: match cfg!(windows) {
                true => Platform::Windows,
                false => Platform::Linux,
            },
            same_device: true,
            copy_suffix: None,
            no_links: false,
        }),
    });
}

fn things(folder: &Path) -> BTreeMap<String, Thing> {
    let mut things = BTreeMap::new();
    on_disk(folder, "", &mut things);
    things
}

/// Restores the snapshot and compares contents, names and times with what is there.
async fn restored_as_it_is(setup: &Setup) {
    fs::create_dir(setup.data.path().join("back")).unwrap();
    #[cfg(windows)]
    support::close_to_others(&setup.data.path().join("back"));
    order_restore(setup, 90);
    until(&setup.mock, "the restore", |s| {
        s.results.iter().any(|(id, _)| *id == 90)
    })
    .await;
    let result = setup.mock.state().results.last().unwrap().1.clone();
    assert!(
        matches!(&result, CommandResult::Restored { failed: 0, warnings, .. } if warnings.is_empty()),
        "{result:?}"
    );
    let below = setup.data.protocol("data").replacen(':', "", 1);
    let back = setup
        .data
        .path()
        .join("back")
        .join(below.trim_start_matches('/'));
    let (back, source) = (things(&back), things(&setup.data.path().join("data")));
    assert_eq!(
        back.keys().collect::<Vec<_>>(),
        source.keys().collect::<Vec<_>>()
    );
    for (name, thing) in &source {
        assert!(back[name] == *thing, "{name:?} came back differently");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_backup_goes_on_and_takes_the_files_as_they_are_then() {
    let setup = setup("hold", big).await;
    let pause = by_the_admin(None);
    {
        let mut state = setup.mock.state();
        state.pause_at_query = Some(pause);
        state.missing_delay = Duration::from_secs(1);
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "held", |s| {
        s.progress.last().is_some_and(|last| last.held)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    {
        let state = setup.mock.state();
        assert_eq!(state.put_attempts, 0, "nothing is sent while held");
        assert!(state.finish.is_none() && state.pages.is_empty());
    }
    let shown = journal(setup.config.path(), "paused", |j| j.pause.is_some()).await;
    assert_eq!(shown.pause.unwrap().until, None);
    let source = setup.data.path().join("data");
    fs::write(source.join("z.txt"), "changed while held").unwrap();
    fs::write(source.join("a.bin"), pseudo(BIG, 2)).unwrap();
    set_pause(&setup.mock, None);
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    {
        let state = setup.mock.state();
        let finish = state.finish.as_ref().unwrap();
        assert_eq!(finish.state, RunState::Succeeded, "{:?}", finish.warnings);
        assert_eq!(state.starts.len(), 1, "the same run");
        let entry = |name: &str| {
            let all = entries(&state);
            all.into_iter().find(|e| e.path.ends_with(name)).unwrap()
        };
        assert_eq!(restore(&state, &entry("/z.txt")), b"changed while held");
        assert!(restore(&state, &entry("/a.bin")) == pseudo(BIG, 2), "a mix");
    }
    restored_as_it_is(&setup).await;
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_ends_a_held_backup_at_once() {
    let setup = setup("cancel", small).await;
    {
        let mut state = setup.mock.state();
        state.pause_at_query = Some(by_the_admin(None));
        state.missing_delay = Duration::from_secs(1);
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "held", |s| {
        s.progress.last().is_some_and(|last| last.held)
    })
    .await;
    let asked = Instant::now();
    setup.mock.state().cancel = true;
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    assert!(asked.elapsed() < Duration::from_secs(5));
    {
        let state = setup.mock.state();
        assert_eq!(state.finish.as_ref().unwrap().state, RunState::Cancelled);
        assert_eq!(state.put_attempts, 0);
    }
    agent.stop().await.unwrap();
}

/// Held too long it ends; the backup is made after the pause and goes on from that run, also when
/// the agent was started anew meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_longer_than_a_run_waits_ends_it_and_it_is_made_after_also_after_a_restart() {
    let mut setup = setup("limit", small).await;
    setup.settings.timing.hold_limit = Duration::from_secs(1);
    {
        let mut state = setup.mock.state();
        state.pause_at_query = Some(by_the_admin(None));
        state.missing_delay = Duration::from_secs(1);
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    {
        let state = setup.mock.state();
        assert!(state.progress.iter().any(|progress| progress.held));
        let finish = state.finish.as_ref().unwrap();
        assert_eq!(finish.state, RunState::Failed);
        assert_eq!(finish.reason.as_ref().unwrap().code, "paused");
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        setup.mock.state().starts.len(),
        1,
        "none begins while paused"
    );
    agent.stop().await.unwrap();

    // Also without the server the agent knows of the pause.
    setup.mock.state().poll_proxy_401 = true;
    let agent = Agent::start(setup.settings.clone());
    journal(setup.config.path(), "still paused", |j| {
        j.pause.is_some() && j.can_pause
    })
    .await;
    setup.mock.state().poll_proxy_401 = false;
    assert_eq!(start_here(setup.config.path()).await, Asked::Paused);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(setup.mock.state().starts.len(), 1);
    setup.mock.state().finish = None;
    set_pause(&setup.mock, None);
    until(&setup.mock, "the second finish", |s| s.finish.is_some()).await;
    {
        let state = setup.mock.state();
        assert_eq!(state.starts.len(), 2);
        assert_eq!(state.starts[1].after, Some(1));
        assert_eq!(state.finish.as_ref().unwrap().state, RunState::Succeeded);
    }
    restored_as_it_is(&setup).await;
    agent.stop().await.unwrap();
}

/// A restore is what somebody waits for: it is never held, and a trial before it in the queue does
/// not hold it up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_runs_during_a_pause_and_a_trial_waits() {
    let setup = setup("restore", small).await;
    setup.mock.state().commands = vec![run_command(11, 3)];
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    set_pause(&setup.mock, Some(by_the_admin(Some(60))));
    journal(setup.config.path(), "paused", |j| j.pause.is_some()).await;
    {
        let mut state = setup.mock.state();
        state.restore_pages = state
            .pages
            .iter()
            .map(|page| page.entries.clone())
            .collect();
        let entry = entries(&state)
            .into_iter()
            .find(|entry| entry.path.ends_with("/z.txt"))
            .unwrap();
        state.commands.push(Command {
            id: 50,
            action: Action::TryRestore {
                snapshot_id: 1,
                paths: vec![entry.path],
                platform: match cfg!(windows) {
                    true => Platform::Windows,
                    false => Platform::Linux,
                },
            },
        });
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    restored_as_it_is(&setup).await;
    assert!(
        !setup.mock.state().results.iter().any(|(id, _)| *id == 50),
        "the trial waits"
    );
    set_pause(&setup.mock, None);
    until(&setup.mock, "the trial", |s| {
        s.results.iter().any(|(id, _)| *id == 50)
    })
    .await;
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_icon_pauses_and_goes_on_and_the_server_is_told_later() {
    let setup = setup("icon", small).await;
    let dir = setup.config.path();
    let agent = Agent::start(setup.settings.clone());
    journal(dir, "can pause", |j| j.can_pause).await;
    setup.mock.state().pause_error = Some((503, 1_000));
    assert_eq!(pause_here(dir, Some(PauseFor::Hour)).await, Asked::Done);
    let shown = journal(dir, "paused", |j| j.pause.is_some()).await;
    let left = shown.pause.unwrap().until.unwrap() - now_ms() / 1000;
    assert!((3500..=3600).contains(&left), "{left}");
    assert_eq!(start_here(dir).await, Asked::Paused);
    // Told after a restart, with the time since.
    agent.stop().await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    setup.mock.state().pause_error = None;
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "told", |s| !s.device_pauses.is_empty()).await;
    {
        let state = setup.mock.state();
        let told = &state.device_pauses[0];
        assert_eq!(told.pause, Some(PauseRequest { minutes: Some(60) }));
        assert!((2..60).contains(&told.seconds_ago), "{}", told.seconds_ago);
    }
    // An order of the admin that was on its way waits.
    setup.mock.state().commands = vec![run_command(11, 3)];
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(setup.mock.state().starts.is_empty());
    assert_eq!(pause_here(dir, None).await, Asked::Done);
    journal(dir, "going on", |j| j.pause.is_none()).await;
    until(&setup.mock, "told again", |s| s.device_pauses.len() == 2).await;
    assert_eq!(setup.mock.state().device_pauses[1].pause, None);
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    assert_eq!(
        setup.mock.state().finish.as_ref().unwrap().state,
        RunState::Succeeded
    );
    assert_eq!(pause_here(dir, Some(PauseFor::Open)).await, Asked::Done);
    until(&setup.mock, "without an end", |s| {
        s.device_pauses.len() == 3
    })
    .await;
    assert_eq!(
        setup.mock.state().device_pauses[2].pause,
        Some(PauseRequest { minutes: None })
    );
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_older_server_is_offered_no_pause_and_hears_of_none() {
    let setup = setup("older", small).await;
    {
        let mut state = setup.mock.state();
        state.takes_pause = false;
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    let shown = journal(setup.config.path(), "a journal", |j| j.can_start).await;
    assert!(!shown.can_pause && shown.pause.is_none());
    let asked = pause_here(setup.config.path(), Some(PauseFor::Open)).await;
    assert_eq!(asked, Asked::Unknown);
    {
        let state = setup.mock.state();
        assert!(state.device_pauses.is_empty());
        assert!(state.progress.iter().all(|progress| !progress.held));
    }
    agent.stop().await.unwrap();
}

/// The clock of the server is a day off, and the pause still lasts as long as it says.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_ends_by_the_clock_of_the_computer_also_without_the_server() {
    let setup = setup("clock", small).await;
    let ahead = 24 * 60 * 60;
    {
        let now = now_ms() + ahead * 1000;
        let mut state = setup.mock.state();
        state.clock_ahead = ahead;
        state.pause = Some(Pause {
            since_ms: now - 3_600_000,
            until_ms: Some(now + 4_000),
            by: PausedBy::Admin,
        });
        state.commands = vec![run_command(11, 3)];
    }
    let began = Instant::now();
    let agent = Agent::start(setup.settings.clone());
    let shown = journal(setup.config.path(), "paused", |j| j.pause.is_some()).await;
    let left = shown.pause.unwrap().until.unwrap() - now_ms() / 1000;
    assert!(left <= 5, "{left}");
    // The mock never says that the pause is over.
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    assert!(began.elapsed() >= Duration::from_secs(3));
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_image_backup_goes_on() {
    let setup = setup("image", small).await;
    let disk = setup.data.path().join("disk.img");
    let content = pseudo(3 * 1024 * 1024 + 17, 3);
    fs::write(&disk, &content).unwrap();
    {
        let mut state = setup.mock.state();
        state.jobs[0].settings.paths = Vec::new();
        state.jobs[0].settings.image = Some(ImageSettings {
            disk: None,
            source: disk
                .to_str()
                .unwrap()
                .trim_start_matches(r"\\?\")
                .to_owned(),
        });
        state.pause_at_query = Some(by_the_admin(None));
        state.missing_delay = Duration::from_secs(1);
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "held", |s| {
        s.progress.last().is_some_and(|last| last.held)
    })
    .await;
    assert_eq!(setup.mock.state().put_attempts, 0);
    set_pause(&setup.mock, None);
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = setup.mock.state();
    assert_eq!(state.finish.as_ref().unwrap().state, RunState::Succeeded);
    let blocks = state.blocks.iter().flat_map(|page| &page.blocks);
    let mut read = Vec::new();
    for block in blocks {
        match block {
            Block::Chunk(id) => read.extend_from_slice(&state.chunks[id]),
            Block::Zero => panic!("no block of the source is empty"),
        }
    }
    assert!(read == content, "the image differs");
}

/// Appends its name and the result to the file `log` beside the data.
fn note(config: &Path, data: &Path, template: &str) -> String {
    let log = data.join("log");
    let log = log.to_str().unwrap().trim_start_matches(r"\\?\");
    let folder = config.join("hooks");
    fs::create_dir_all(&folder).unwrap();
    let (name, text) = match cfg!(windows) {
        true => (
            format!("{template}.ps1"),
            format!("Add-Content '{log}' \"{template} $env:HANGAR_BACKUP_RESULT\""),
        ),
        false => (
            format!("{template}.sh"),
            format!("#!/bin/sh\necho \"{template} $HANGAR_BACKUP_RESULT\" >> '{log}'\n"),
        ),
    };
    fs::write(folder.join(&name), text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for path in [folder.clone(), folder.join(&name)] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    name
}

/// What the program before has stopped must not stay stopped for the length of a pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_with_a_program_before_ends_at_once_and_begins_anew_after_the_pause() {
    let setup = setup("hooks", small).await;
    let hooks = Hooks {
        before: Some(note(setup.config.path(), setup.data.path(), "before")),
        after: Some(note(setup.config.path(), setup.data.path(), "after")),
    };
    {
        let mut state = setup.mock.state();
        state.jobs[0].settings.hooks = Some(hooks);
        state.pause_at_query = Some(by_the_admin(None));
        state.missing_delay = Duration::from_secs(1);
        state.commands = vec![run_command(11, 3)];
    }
    let log = || {
        let text = fs::read_to_string(setup.data.path().join("log")).unwrap_or_default();
        let lines = text.lines().map(|line| line.trim_end().to_owned());
        lines.collect::<Vec<_>>()
    };
    let agent = Agent::start(setup.settings.clone());
    // Far sooner than the time a held run waits.
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    assert!(!held(&setup.mock));
    {
        let state = setup.mock.state();
        assert!(state.progress.iter().all(|progress| !progress.held));
        let finish = state.finish.as_ref().unwrap();
        assert_eq!(finish.reason.as_ref().unwrap().code, "paused");
        assert_eq!(log(), ["before", "after failed"]);
    }
    setup.mock.state().finish = None;
    set_pause(&setup.mock, None);
    until(&setup.mock, "the second finish", |s| s.finish.is_some()).await;
    assert_eq!(
        setup.mock.state().finish.as_ref().unwrap().state,
        RunState::Succeeded
    );
    assert_eq!(
        log(),
        ["before", "after failed", "before", "after succeeded"]
    );
    agent.stop().await.unwrap();
}

/// Only one thing is done at a time, so the held run ends for it and is made after the pause.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_runs_while_a_backup_is_held() {
    let setup = setup("restore-held", small).await;
    setup.mock.state().commands = vec![run_command(11, 3)];
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "finish", |s| s.finish.is_some()).await;
    let pages: Vec<_> = {
        let state = setup.mock.state();
        state.pages.iter().map(|p| p.entries.clone()).collect()
    };
    fs::write(setup.data.path().join("data/new.bin"), pseudo(100_000, 9)).unwrap();
    {
        let mut state = setup.mock.state();
        state.finish = None;
        state.progress.clear();
        state.pause_at_query = Some(by_the_admin(None));
        state.missing_delay = Duration::from_secs(1);
        state.commands.push(run_command(12, 3));
    }
    until(&setup.mock, "held", |s| {
        s.progress.last().is_some_and(|progress| progress.held)
    })
    .await;
    fs::create_dir(setup.data.path().join("back")).unwrap();
    order_restore(&setup, 90);
    setup.mock.state().restore_pages = pages;
    until(&setup.mock, "the restore during the pause", |s| {
        s.results.iter().any(|(id, _)| *id == 90)
    })
    .await;
    {
        let mut state = setup.mock.state();
        let finish = state.finish.take().unwrap();
        assert_eq!(finish.reason.unwrap().code, "paused");
        assert!(state.pause.is_some(), "the pause lasts");
        // The mock takes the pages of one run only.
        state.pages.clear();
    }
    set_pause(&setup.mock, None);
    until(&setup.mock, "the backup", |s| s.finish.is_some()).await;
    let state = setup.mock.state().finish.as_ref().unwrap().state;
    assert_eq!(state, RunState::Succeeded);
    agent.stop().await.unwrap();
}

/// Whoever goes on while the program after still runs starts the programs no sooner for it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_and_going_on_does_not_run_the_programs_again_at_once() {
    programs_run_once("hooks-again", true).await;
}

/// Nor when the network is taken away, so that the server never hears why the run ended.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nor_does_it_without_the_server() {
    programs_run_once("hooks-again-alone", false).await;
}

#[cfg(windows)]
async fn programs_run_once(name: &str, reachable: bool) {
    let setup = setup(name, small).await;
    let dir = setup.config.path();
    let before = note(dir, setup.data.path(), "before");
    let after = note(dir, setup.data.path(), "after");
    let script = dir.join("hooks").join(&after);
    let text = fs::read_to_string(&script).unwrap();
    fs::write(&script, format!("{text}\nStart-Sleep 3\n")).unwrap();
    let log = || fs::read_to_string(setup.data.path().join("log")).unwrap_or_default();
    let logged = async |word: &str| {
        for _ in 0..400 {
            if log().contains(word) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no {word}");
    };
    {
        let mut state = setup.mock.state();
        state.jobs[0].settings.hooks = Some(Hooks {
            before: Some(before),
            after: Some(after),
        });
        state.missing_delay = Duration::from_secs(3);
        state.finish_error = (!reachable).then_some((503, 1000));
    }
    let agent = Agent::start(setup.settings.clone());
    journal(dir, "can pause", |j| j.can_pause).await;
    assert_eq!(start_here(dir).await, Asked::Queued);
    logged("before").await;
    assert_eq!(pause_here(dir, Some(PauseFor::Hour)).await, Asked::Done);
    logged("after").await;
    assert!(setup.mock.state().finish.is_none(), "it still runs");
    assert_eq!(pause_here(dir, None).await, Asked::Done);
    until(&setup.mock, "finish", |s| match reachable {
        true => s.finish.is_some(),
        false => s.finish_attempts > 0,
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(setup.mock.state().starts.len(), 1);
    agent.stop().await.unwrap();
}

/// The same without a pause: a run that fails while the network is gone is made again, but its
/// programs rest first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_the_server_did_not_hear_of_does_not_run_the_programs_again_at_once() {
    let setup = setup("hooks-unheard", small).await;
    let dir = setup.config.path();
    let before = note(dir, setup.data.path(), "before");
    let script = dir.join("hooks").join(&before);
    let text = fs::read_to_string(&script).unwrap();
    fs::write(&script, format!("{text}\nexit 3\n")).unwrap();
    {
        let mut state = setup.mock.state();
        state.jobs[0].settings.hooks = Some(Hooks {
            before: Some(before),
            after: None,
        });
        state.finish_error = Some((503, 1000));
        state.commands = vec![run_command(11, 3)];
    }
    let agent = Agent::start(setup.settings.clone());
    until(&setup.mock, "finish", |s| s.finish_attempts > 0).await;
    // Noted for later first and only then no longer as running, so that nothing is lost between.
    let put_off = || dir.join("later.json").exists() && !dir.join("running.json").exists();
    for _ in 0..400 {
        if put_off() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(put_off());
    setup.mock.state().finish_error = None;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(setup.mock.state().starts.len(), 1);
    let log = fs::read_to_string(setup.data.path().join("log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    agent.stop().await.unwrap();
}
