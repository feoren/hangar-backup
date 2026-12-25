//! The agent and the real server together: what is backed up must come back with its contents,
//! names and times.

use std::collections::BTreeMap;
use std::fs;
use std::time::{Duration, SystemTime};

use hangar_backup_agent::{ask_for_backup, read_journal, read_status, Asked, Status};
use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::{BackupKind, RunState, Trigger};
use hangar_backup_server::app::Browsed;
use hangar_backup_server::store::Store;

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
    let runs = server.app.jobs.runs(Default::default()).await.unwrap();
    let first = runs.last().unwrap();
    assert_eq!((first.state, second.kind), (RunState::Failed, first.kind));
    let mut expected = BTreeMap::new();
    on_disk(&source, &path, &mut expected);
    assert!(server.read_back(second.id).await == expected);
    agent.stop().await.unwrap();
    server.stop().await;
}

/// Cancelled while the agent was gone: the run ends as cancelled, and none goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_cancelled_while_the_agent_was_gone_stays_cancelled() {
    let dir = TempDir::new("real-cancelled");
    let root = dir.path();
    let source = root.join("source");
    for n in 0..12 {
        write(&source.join(format!("{n}.bin")), &noise(5_000_000, n + 1));
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    let mut agent = killable(root);
    server.order(job).await;
    while chunk_files(root).len() < 5 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    agent.end();
    let runs = server.app.jobs.runs(Default::default()).await.unwrap();
    server.app.store.cancel_run(runs[0].id).await.unwrap();
    let _agent = killable(root);
    let run = server.ended(1).await;
    assert_eq!(run.state, RunState::Cancelled);
    let told = server.app.store.report(run.id).await.unwrap();
    assert_eq!(
        told.reason.map(|reason| reason.code).as_deref(),
        Some("cancelled")
    );
    assert_eq!(told.message.as_deref(), Some("Cancelled by the admin."));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let runs = server.app.jobs.runs(Default::default()).await.unwrap();
    assert_eq!(runs.len(), 1);
    server.stop().await;
}

/// The agent as a process of its own, ended when the test lets go of it, however it ends.
struct Killable(std::process::Child);

impl Killable {
    fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Killable {
    fn drop(&mut self) {
        self.end();
    }
}

fn killable(root: &std::path::Path) -> Killable {
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_hangar-backup-agent"))
        .arg("run")
        .env("HANGAR_BACKUP_AGENT_DIR", root.join("agent"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    Killable(child)
}

/// The agent's process is ended by force in the middle of a backup, as by a crash or a power cut.
/// The next one tells that run as failed, goes on with it, and what it backed up comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_goes_on_after_the_agent_was_killed_in_the_middle() {
    let dir = TempDir::new("real-killed");
    let root = dir.path();
    let source = root.join("source");
    for n in 0..12 {
        write(&source.join(format!("{n}.bin")), &noise(5_000_000, n + 1));
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    let mut agent = killable(root);
    server.order(job).await;
    for _ in 0..24_000 {
        if chunk_files(root).len() >= 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    agent.end();
    assert!(root.join("agent/running.json").is_file());

    let mut agent = killable(root);
    let second = server.ended(2).await;
    assert_eq!(second.state, RunState::Succeeded);
    let runs = server.app.jobs.runs(Default::default()).await.unwrap();
    assert_eq!(runs[1].state, RunState::Failed);
    let request = RestoreRequest {
        device_id: None,
        paths: vec![dir.protocol("source")],
        target: RestoreTarget::Folder {
            path: dir.protocol("target"),
        },
        existing: Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    let command = server.order_restore(second.id, request).await;
    let answer = server.answer(command).await;
    assert!(
        matches!(answer, CommandResult::Restored { files: 12, .. }),
        "{answer:?}"
    );
    let files = |root: &std::path::Path| {
        let mut found = BTreeMap::new();
        on_disk(root, "", &mut found);
        let mut files: Vec<_> = found
            .into_values()
            .filter_map(|thing| thing.content.map(|content| (content, thing.modified_ns)))
            .collect();
        files.sort();
        files
    };
    assert!(files(&root.join("target")) == files(&source));
    // Over: nothing is left to go on with.
    for _ in 0..600 {
        if !root.join("agent/running.json").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!root.join("agent/running.json").exists());
    agent.end();
    server.stop().await;
}

/// The agent stays on while the server gets its database anew. It knows the commands it has done by
/// their number, so a new one under an old number would be reported as done without a backup.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_order_after_the_database_was_lost_or_put_back_makes_a_backup() {
    let dir = TempDir::new("real-database");
    let root = dir.path();
    write(&root.join("source/file"), b"contents");
    let server = Server::start(root, "127.0.0.1:0").await;
    let address = server.address.to_string();
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], Vec::new()).await;
    server.back_up(job).await;
    server.back_up(job).await;
    server.stop().await;

    let database = root.join("server/data/hangar-backup.db");
    let copy = fs::read(&database).unwrap();
    fs::remove_file(&database).unwrap();
    let (data, config) = (root.join("server/data"), root.join("server/config"));
    let rebuilt = Store::rebuild(&data, &config).await.unwrap();
    assert_eq!(rebuilt.snapshots, 2);
    let server = Server::start(root, &address).await;
    let third = server.back_up(job).await;
    let fourth = server.back_up(job).await;
    server.stop().await;

    fs::write(&database, copy).unwrap();
    let server = Server::start(root, &address).await;
    let fifth = server.back_up(job).await;
    assert!(fifth > fourth && fourth > third);
    // A restore has its number from the same row.
    let request = RestoreRequest {
        device_id: None,
        paths: vec![format!("{path}/file")],
        target: RestoreTarget::Folder {
            path: dir.protocol("target"),
        },
        existing: Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    let command = server.order_restore(fifth, request).await;
    let answer = server.answer(command).await;
    assert!(
        matches!(answer, CommandResult::Restored { files: 1, .. }),
        "{answer:?}"
    );
    let mut restored = BTreeMap::new();
    on_disk(&root.join("target"), "", &mut restored);
    let contents: Vec<_> = restored.into_values().filter_map(|t| t.content).collect();
    assert_eq!(contents, [b"contents"]);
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
    jobs["jobs"][&key]["done"] = "2020-01-01T00:00:00Z".into();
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
    let only = server.ended(1).await.id;
    assert_eq!(server.read_back(only).await.len(), 2);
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
    jobs["jobs"][&key]["done"] = "2020-01-01T00:00:00Z".into();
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

/// What the icon beside the clock shows, from the first job to the end of the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_status_follows_the_backups() {
    let dir = TempDir::new("real-status");
    let root = dir.path();
    for n in 0..12 {
        let path = root.join(format!("source/{n}.bin"));
        write(&path, &noise(5_000_000, n + 1));
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let folder = root.join("agent");
    let until = async |status: Status| {
        // A server without optimization reads the whole backup twice in one of them.
        for _ in 0..12_000 {
            if read_status(&folder, SystemTime::now()) == status {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let shown = read_status(&folder, SystemTime::now());
        panic!("{status:?} never came, only {shown:?}");
    };
    let agent = Agent::start(settings(&folder));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    until(Status::Missing).await;
    server.order(job).await;
    until(Status::Running).await;
    until(Status::Saved).await;
    // The agent ends in the middle of a backup, however long that end takes.
    server.order(job).await;
    until(Status::Running).await;
    agent.stop().await.unwrap();
    assert_eq!(read_status(&folder, SystemTime::now()), Status::Idle);
    // The backup it was cut off in goes on with the next start.
    let agent = Agent::start(settings(&folder));
    until(Status::Saved).await;
    fs::rename(root.join("source"), root.join("gone")).unwrap();
    server.order(job).await;
    until(Status::Failed).await;
    agent.stop().await.unwrap();

    // Somebody at the computer starts one from the icon.
    fs::rename(root.join("gone"), root.join("source")).unwrap();
    let agent = Agent::start(settings(&folder));
    until(Status::Failed).await;
    let runs = server
        .app
        .jobs
        .runs(Default::default())
        .await
        .unwrap()
        .len();
    // Taken once the server has named the jobs.
    let asked = async || {
        let folder = folder.clone();
        let asked = tokio::task::spawn_blocking(move || ask_for_backup(&folder, job));
        asked.await.unwrap()
    };
    let mut answer = asked().await;
    for _ in 0..600 {
        if !matches!(answer, Err(_) | Ok(Asked::Unknown)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        answer = asked().await;
    }
    assert_eq!(answer.unwrap(), Asked::Queued);
    let run = server.ended(runs + 1).await;
    assert_eq!(
        (run.state, run.trigger),
        (RunState::Succeeded, Trigger::Local)
    );
    until(Status::Saved).await;
    assert!(read_journal(&folder).unwrap().can_start);
    assert_eq!(asked().await.unwrap(), Asked::Soon);
    agent.stop().await.unwrap();
    assert!(asked().await.is_err(), "nobody listens any more");

    // Without the server the missed time shows all the same.
    let agent = Agent::start(settings(&folder));
    server.schedule(job, BackupKind::Incremental).await;
    server.order(job).await;
    // The status says so already from the backup before.
    server.ended(runs + 2).await;
    until(Status::Saved).await;
    agent.stop().await.unwrap();
    server.stop().await;
    let note = folder.join("schedule.json");
    let mut jobs: serde_json::Value = serde_json::from_slice(&fs::read(&note).unwrap()).unwrap();
    jobs["jobs"][&job.to_string()]["done"] = "2020-01-01T00:00:00Z".into();
    fs::write(&note, jobs.to_string()).unwrap();
    let agent = Agent::start(settings(&folder));
    until(Status::Missing).await;
    agent.stop().await.unwrap();

    // Another server also has a job 1.
    let server = Server::start(&root.join("other"), "127.0.0.1:0").await;
    server.connect_again(root).await;
    let agent = Agent::start(settings(&folder));
    assert_eq!(
        server.job(vec![dir.protocol("source")], Vec::new()).await,
        job
    );
    until(Status::Missing).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(read_status(&folder, SystemTime::now()), Status::Missing);
    agent.stop().await.unwrap();
    server.stop().await;
}

/// What an installation asks before it calls itself a success.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_installation_learns_that_its_device_was_removed() {
    let dir = TempDir::new("real-removed");
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let settings = settings(&dir.path().join("agent"));
    assert!(!hangar_backup_agent::system::removed_on_server(&settings).await);
    let devices = server.app.devices.list(0).await.unwrap();
    server.app.devices.remove(devices[0].id).await.unwrap();
    assert!(hangar_backup_agent::system::removed_on_server(&settings).await);
    // Without an answer nothing is claimed.
    server.stop().await;
    let mut settings = settings;
    settings.timing.request_limit = Duration::from_secs(1);
    assert!(!hangar_backup_agent::system::removed_on_server(&settings).await);
}
