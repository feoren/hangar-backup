//! The agent and the real server together: what is backed up must come back with its contents,
//! names and times.

use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

use hangar_backup_protocol::{BackupKind, RunState, Trigger};
use hangar_backup_server::app::Browsed;

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_backup_comes_back_and_heals_damage() {
    let dir = TempDir::new("real");
    let root = dir.path();
    let source = root.join("source");
    make_tree(&source);
    write(&source.join("a/skipped.tmp"), b"excluded");
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], vec!["*.tmp".into()]).await;

    server.order(job).await;
    let first = server.ended(1).await;
    assert_eq!(first.state, RunState::Succeeded);
    let mut expected = BTreeMap::new();
    on_disk(&source, &path, &mut expected);
    assert!(expected.remove(&format!("{path}/a/skipped.tmp")).is_some());
    let restored = server.read_back(first.id).await;
    let names = |things: &BTreeMap<String, Thing>| things.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&restored), names(&expected));
    for (name, thing) in &expected {
        assert!(restored[name] == *thing, "{name} came back differently");
    }
    let folders = expected.values().filter(|t| t.content.is_none()).count();
    assert_eq!(first.stats.folders, folders as u64);
    assert_eq!(first.stats.files, (expected.len() - folders) as u64);
    // The copy travels once.
    assert!(first.stats.bytes > 18_000_000 && first.stats.bytes_uploaded < 10_000_000);

    // Nothing changed, so nothing travels, except what got damaged on the server.
    let damaged = chunk_files(root)
        .into_iter()
        .max_by_key(|file| file.metadata().unwrap().len())
        .unwrap();
    server.order(job).await;
    assert_eq!(server.ended(2).await.stats.bytes_uploaded, 0);
    let mut bytes = fs::read(&damaged).unwrap();
    bytes[1000] ^= 1;
    fs::write(&damaged, bytes).unwrap();
    server.order(job).await;
    let third = server.ended(3).await;
    assert_eq!(third.state, RunState::Succeeded);
    assert!(third.stats.bytes_uploaded > 0);
    assert!(
        server.read_back(first.id).await == expected,
        "healed as well"
    );

    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_restarts_during_a_run_costs_only_that_run() {
    let dir = TempDir::new("real-restart");
    let root = dir.path();
    let source = root.join("source");
    for n in 0..12 {
        write(&source.join(format!("{n}.bin")), &noise(5_000_000, n + 1));
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    let address = server.address.to_string();
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], Vec::new()).await;
    server.order(job).await;
    while chunk_files(root).len() < 5 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    server.stop().await;

    let server = Server::start(root, &address).await;
    // The agent starts again by itself.
    let second = server.ended(2).await;
    assert_eq!(second.state, RunState::Succeeded);
    assert!(second.stats.bytes_uploaded < second.stats.bytes);
    let first = server.app.jobs.run(1).await.unwrap();
    assert_eq!((first.state, second.kind), (RunState::Failed, first.kind));
    let mut expected = BTreeMap::new();
    on_disk(&source, &path, &mut expected);
    assert!(server.read_back(second.id).await == expected);
    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_admin_looks_into_a_folder_of_the_device() {
    let dir = TempDir::new("real-browse");
    std::fs::create_dir_all(dir.path().join("source/folder")).unwrap();
    std::fs::write(dir.path().join("source/file"), b"123").unwrap();
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let device = server.app.devices.list(0).await.unwrap()[0].id;
    let source = dir.protocol("source");
    let Browsed::Folder(entries, false) = server
        .app
        .browse(device, Some(source.clone()))
        .await
        .unwrap()
    else {
        panic!("not listed");
    };
    let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, ["folder", "file"]);
    let roots = server.app.browse(device, None).await.unwrap();
    assert!(matches!(roots, Browsed::Folder(roots, false) if !roots.is_empty()));
    let gone = server
        .app
        .browse(device, Some(format!("{source}/gone")))
        .await;
    assert!(matches!(gone.unwrap(), Browsed::Refused));
    agent.stop().await.unwrap();
    server.stop().await;
}

/// The device was off for two days: one backup makes up for both times, and it is not made again
/// after another start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missed_time_is_caught_up_once() {
    let dir = TempDir::new("real-schedule");
    let root = dir.path();
    write(&root.join("source/file"), b"content");
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.schedule(job, BackupKind::Incremental).await;

    let agent = Agent::start(settings(&root.join("agent")));
    let note = root.join("agent/schedule.json");
    while !note.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    agent.stop().await.unwrap();
    let runs = server.app.jobs.runs(Default::default()).await.unwrap();
    assert!(runs.is_empty(), "a new job has missed nothing");

    let mut jobs: serde_json::Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
    let key = job.to_string();
    jobs[&key]["done"] = "2020-01-01T00:00:00Z".into();
    fs::write(&note, jobs.to_string()).unwrap();
    for _ in 0..2 {
        let agent = Agent::start(settings(&root.join("agent")));
        let run = server.ended(1).await;
        assert_eq!(run.state, RunState::Succeeded);
        assert_eq!(
            (run.trigger, run.kind),
            (Trigger::Schedule, BackupKind::Full)
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        agent.stop().await.unwrap();
    }
    assert_eq!(server.read_back(1).await.len(), 2);
    server.stop().await;
}

/// Who switches the computer off in the middle of a backup gets it at the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_cut_off_by_the_end_of_the_agent_is_due_again() {
    let dir = TempDir::new("real-schedule-cut");
    let root = dir.path();
    for n in 0..12 {
        let path = root.join(format!("source/{n}.bin"));
        write(&path, &noise(5_000_000, n + 1));
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.schedule(job, BackupKind::Full).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let note = root.join("agent/schedule.json");
    while !note.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    agent.stop().await.unwrap();
    let mut jobs: serde_json::Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
    let key = job.to_string();
    jobs[&key]["done"] = "2020-01-01T00:00:00Z".into();
    fs::write(&note, jobs.to_string()).unwrap();

    let agent = Agent::start(settings(&root.join("agent")));
    while chunk_files(root).len() < 5 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    agent.stop().await.unwrap();
    assert_eq!(server.ended(1).await.state, RunState::Failed);
    let agent = Agent::start(settings(&root.join("agent")));
    let second = server.ended(2).await;
    assert_eq!(second.state, RunState::Succeeded);
    assert_eq!(second.trigger, Trigger::Schedule);
    agent.stop().await.unwrap();
    server.stop().await;
}
