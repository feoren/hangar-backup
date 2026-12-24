//! Jobs that back up when their drive is there, against the small server of the tests, with the
//! drive the tests themselves lie on.

mod support;

use std::time::Duration;

use hangar_backup_agent::testing::{drive_of, Hooks};
use hangar_backup_agent::Access;
use hangar_backup_protocol::agent::DeviceToken;
use hangar_backup_protocol::ChunkId;
use hangar_backup_protocol::{OnConnect, RunState, Trigger};
use support::{entries, job, run_command, settings, until, Agent, Mock, TempDir, TOKEN};

/// An agent with one job that waits for this volume, of a folder with one file.
async fn waiting(name: &str, volume: Option<&str>, path: Option<String>) -> Option<Set> {
    // One test pulls every drive out, for the whole process: they take turns.
    let hooks = Hooks::take();
    let data = TempDir::new(&format!("{name}-data"));
    std::fs::write(data.path().join("file"), b"content").unwrap();
    // A container may have no disk of its own to wait for.
    let (_, own) = drive_of(&data.protocol("file"))?;
    let config = TempDir::new(&format!("{name}-config"));
    let mock = Mock::start().await;
    {
        let mut state = mock.state();
        state.revision = 1;
        state.takes_reasons = true;
        let mut waits = job(3, vec![path.unwrap_or_else(|| data.protocol("file"))], &[]);
        waits.settings.on_connect = Some(OnConnect {
            volume: volume.map_or(own, str::to_owned),
            every_hours: 24,
        });
        state.jobs = vec![waits];
    }
    Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(config.path())
    .unwrap();
    Some(Set {
        data,
        config,
        mock,
        hooks,
    })
}

struct Set {
    data: TempDir,
    config: TempDir,
    mock: Mock,
    hooks: Hooks,
}

#[tokio::test(flavor = "multi_thread")]
async fn the_drive_that_is_there_is_backed_up_once_also_after_a_restart() {
    let Some(set) = waiting("connected", None, None).await else {
        return;
    };
    let _keep = &set.data;
    let agent = Agent::start(settings(set.config.path()));
    until(&set.mock, "finish", |state| state.finish.is_some()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    agent.stop().await.unwrap();
    let agent = Agent::start(settings(set.config.path()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    agent.stop().await.unwrap();
    let state = set.mock.state();
    assert_eq!(state.starts.len(), 1, "once within the hours");
    assert_eq!(state.starts[0].trigger, Trigger::Connected);
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Succeeded, "{finish:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drive_that_is_elsewhere_now_fails_the_run_and_says_where_it_is() {
    let elsewhere = if cfg!(windows) {
        "Q:/photos"
    } else {
        "/nowhere/photos"
    };
    let Some(set) = waiting("moved-drive", None, Some(elsewhere.into())).await else {
        return;
    };
    // A path below the root of the system would lie on it.
    if cfg!(not(windows)) && drive_of(elsewhere).is_some() {
        return;
    }
    let agent = Agent::start(settings(set.config.path()));
    until(&set.mock, "finish", |state| state.finish.is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    agent.stop().await.unwrap();
    let state = set.mock.state();
    assert_eq!(state.starts.len(), 1, "tried once while the drive stays");
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed);
    let reason = finish.reason.as_ref().unwrap();
    assert_eq!(reason.code, "drive_moved");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_happens_without_the_drive() {
    let Some(set) = waiting("connected-absent", Some("no-such-volume"), None).await else {
        return;
    };
    let agent = Agent::start(settings(set.config.path()));
    tokio::time::sleep(Duration::from_millis(700)).await;
    agent.stop().await.unwrap();
    assert!(set.mock.state().starts.is_empty());
}

/// What the agent has noted: where the drive of job 3 was last seen.
fn seen_at(config: &TempDir, place: &str) {
    let mut origin = ChunkId::of(TOKEN.as_bytes()).to_string();
    origin.truncate(16);
    let note = format!("{{\"origin\":\"{origin}\",\"good\":{{}},\"place\":{{\"3\":\"{place}\"}}}}");
    std::fs::write(config.path().join("connected.json"), note).unwrap();
}

/// A backup ordered by hand while the drive is away: what lies where it was is not it.
#[tokio::test(flavor = "multi_thread")]
async fn what_lies_where_the_missing_drive_was_is_not_backed_up() {
    for mixed in [false, true] {
        let Some(set) = waiting("stand-in", Some("no-such-volume"), None).await else {
            return;
        };
        std::fs::create_dir(set.data.path().join("stick")).unwrap();
        std::fs::write(set.data.path().join("stick/other"), b"another stick's").unwrap();
        let stick = set.data.protocol("stick");
        {
            let mut state = set.mock.state();
            state.jobs[0].settings.paths = match mixed {
                true => vec![set.data.protocol("file"), stick.clone()],
                false => vec![stick.clone()],
            };
            state.commands = vec![run_command(11, 3)];
        }
        seen_at(&set.config, &stick);
        let agent = Agent::start(settings(set.config.path()));
        until(&set.mock, "finish", |state| state.finish.is_some()).await;
        agent.stop().await.unwrap();
        let state = set.mock.state();
        let finish = state.finish.as_ref().unwrap();
        let backed_up: Vec<_> = entries(&state).into_iter().map(|e| e.path).collect();
        assert!(
            !backed_up.iter().any(|path| path.ends_with("/other")),
            "{backed_up:?}"
        );
        if mixed {
            assert_eq!(finish.state, RunState::Warnings, "{finish:?}");
            let code =
                |w: &hangar_backup_protocol::Warning| w.reason.as_ref().unwrap().code.clone();
            assert_eq!(
                finish.warnings.iter().map(code).collect::<Vec<_>>(),
                ["drive_missing"]
            );
            assert_eq!(finish.stats.files, 1);
        } else {
            assert_eq!(finish.state, RunState::Failed, "{finish:?}");
            assert_eq!(finish.reason.as_ref().unwrap().code, "drive_missing");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drive_pulled_out_during_the_backup_fails_the_run() {
    let Some(set) = waiting("pulled", None, None).await else {
        return;
    };
    set.hooks
        .before_open(|_| hangar_backup_agent::testing::hide_drives());
    let agent = Agent::start(settings(set.config.path()));
    until(&set.mock, "finish", |state| state.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = set.mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Failed, "{finish:?}");
    assert_eq!(finish.reason.as_ref().unwrap().code, "drive_removed");
}

/// A run without the drive backs up what else there is; it does not stand for the one the drive
/// is waited for.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_without_the_drive_does_not_stand_for_the_one_with_it() {
    let Some(set) = waiting("without-drive", None, None).await else {
        return;
    };
    hangar_backup_agent::testing::hide_drives();
    set.mock.state().commands = vec![run_command(11, 3)];
    let agent = Agent::start(settings(set.config.path()));
    until(&set.mock, "finish", |state| state.finish.is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    set.mock.state().pages.clear();
    set.hooks.show_drives();
    until(&set.mock, "the drive's run", |state| {
        state.finishes.len() == 2
    })
    .await;
    agent.stop().await.unwrap();
    assert_eq!(set.mock.state().starts[1].trigger, Trigger::Connected);
}

/// Paths beside those on the drive are there: the job is backed up when the drive is connected.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_with_more_than_the_drive_is_backed_up_when_it_is_connected() {
    let Some(set) = waiting("partly", None, None).await else {
        return;
    };
    let elsewhere = if cfg!(windows) {
        "Z:/not-there"
    } else {
        "/not-there"
    };
    // A path below the root of the system would lie on it.
    if cfg!(not(windows)) && drive_of(elsewhere) == drive_of(&set.data.protocol("file")) {
        return;
    }
    set.mock.state().jobs[0]
        .settings
        .paths
        .push(elsewhere.into());
    let agent = Agent::start(settings(set.config.path()));
    until(&set.mock, "finish", |state| state.finish.is_some()).await;
    agent.stop().await.unwrap();
    let state = set.mock.state();
    assert_eq!(state.starts[0].trigger, Trigger::Connected);
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Warnings, "{finish:?}");
    assert_eq!(finish.stats.files, 1);
}
