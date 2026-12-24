//! Pausing with the real server, by the icon and by the admin: both sides know of it, and after going
//! on the backup holds what is on the disk.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use hangar_backup_agent::{ask_for_pause, read_journal, Asked, PauseFor};
use hangar_backup_protocol::admin::Run;
use hangar_backup_protocol::agent::DeviceLimits;
use hangar_backup_protocol::ease::{Pause, PauseRequest, PausedBy};
use hangar_backup_protocol::RunState;

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

/// The pause of the device as the server has it, once it is as `wanted`.
async fn server_pause(server: &Server, wanted: bool) -> Option<Pause> {
    for _ in 0..600 {
        let pause = server.app.devices.list(0).await.unwrap()[0].pause;
        if pause.is_some() == wanted {
            return pause;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the server did not hear of the pause: wanted {wanted}");
}

async fn same_as_on_disk(server: &Server, snapshot: i64, source: &Path) {
    let mut disk = BTreeMap::new();
    on_disk(source, "", &mut disk);
    let kept = server.read_back(snapshot).await;
    for (name, thing) in &disk {
        let found = kept
            .iter()
            .find(|(path, _)| path.ends_with(&format!("/source{name}")));
        let found = found.unwrap_or_else(|| panic!("{name} is missing")).1;
        assert!(found == thing, "{name} differs");
    }
}

async fn pause_by_admin(server: &Server, minutes: Option<Option<u32>>) {
    let device = server.app.devices.list(0).await.unwrap()[0].id;
    let request = minutes.map(|minutes| PauseRequest { minutes });
    let devices = &server.app.devices;
    devices.set_pause(device, request, now_ms()).await.unwrap();
    server.app.changes.send_replace(());
}

/// The newest run, once it is as wanted.
async fn run_that(server: &Server, what: &str, wanted: impl Fn(&Run) -> bool) -> Run {
    for _ in 0..1200 {
        let runs = server.app.jobs.runs(Default::default()).await.unwrap();
        if let Some(run) = runs.into_iter().next().filter(&wanted) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no run that {what}");
}

/// A backup that sends slowly enough to be paused in the middle, and the admin pauses it.
async fn paused_in_the_middle(server: &Server, source: &Path) -> i64 {
    make_tree(source);
    write(&source.join("large.bin"), &noise(12 * 1024 * 1024, 7));
    let device = server.app.devices.list(0).await.unwrap()[0].id;
    let limits = DeviceLimits {
        upload_kib_per_second: Some(2048),
        ..DeviceLimits::default()
    };
    // The agent says with its first poll that it keeps to limits.
    for tried in 0.. {
        match server.app.devices.set_limits(device, &limits).await {
            Ok(()) => break,
            Err(error) if tried == 600 => panic!("{error}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    let path = hangar_backup_agent::paths::to_protocol(source).unwrap();
    let job = server.job(vec![path], Vec::new()).await;
    server.order(job).await;
    let sends = |run: &Run| run.state == RunState::Running && run.stats.bytes_read > 0;
    let run = run_that(server, "sends", sends).await;
    pause_by_admin(server, Some(None)).await;
    run.id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_admin_holds_a_running_backup_which_goes_on_and_is_whole() {
    let dir = TempDir::new("pause-admin");
    let source = dir.path().join("source");
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let run = paused_in_the_middle(&server, &source).await;
    let held = run_that(&server, "is held", |run| run.held).await;
    assert_eq!((held.id, held.state), (run, RunState::Running));
    pause_by_admin(&server, None).await;
    let ended = server.ended(1).await;
    assert_eq!((ended.id, ended.held), (run, false));
    assert_eq!(ended.state, RunState::Succeeded);
    same_as_on_disk(&server, run, &source).await;
    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_held_for_too_long_fails_for_the_pause_and_is_made_after_it() {
    let dir = TempDir::new("pause-too-long");
    let source = dir.path().join("source");
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let mut settings = settings(&dir.path().join("agent"));
    settings.timing.hold_limit = Duration::from_secs(1);
    let agent = Agent::start(settings);
    let run = paused_in_the_middle(&server, &source).await;
    let ended = server.ended(1).await;
    assert_eq!((ended.id, ended.state), (run, RunState::Failed));
    assert!(!ended.restorable);
    let report = server.app.store.report(run).await.unwrap();
    let reason = report.reason.map(|reason| reason.code);
    assert_eq!(reason.as_deref(), Some("paused"));
    // Nothing begins while it lasts, also not over many looks at the schedule.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let runs = server.app.jobs.runs(Default::default()).await.unwrap();
    assert_eq!(runs.len(), 1);
    pause_by_admin(&server, None).await;
    let made = server.ended(2).await;
    assert_eq!(made.state, RunState::Succeeded);
    same_as_on_disk(&server, made.id, &source).await;
    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_made_with_the_icon_reaches_the_server_and_the_backup_after_it_is_whole() {
    let dir = TempDir::new("pause-server");
    let source = dir.path().join("source");
    make_tree(&source);
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let folder = dir.path().join("agent");
    let agent = Agent::start(settings(&folder));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.back_up(job).await;
    for _ in 0..600 {
        if read_journal(&folder).is_some_and(|journal| journal.can_pause) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let ask = |pause| {
        let folder = folder.clone();
        tokio::task::spawn_blocking(move || ask_for_pause(&folder, pause))
    };
    let answer = ask(Some(PauseFor::Hour)).await.unwrap().unwrap();
    assert_eq!(answer, Asked::Done);
    let pause = server_pause(&server, true).await.unwrap();
    assert_eq!(pause.by, PausedBy::Device);
    assert_eq!(pause.until_ms.unwrap() - pause.since_ms, 60 * 60_000);
    write(&source.join("after-the-pause.txt"), b"new");
    assert_eq!(ask(None).await.unwrap().unwrap(), Asked::Done);
    server_pause(&server, false).await;
    let snapshot = server.back_up(job).await;
    same_as_on_disk(&server, snapshot, &source).await;
    agent.stop().await.unwrap();
    server.stop().await;
}
