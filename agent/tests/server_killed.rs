//! The server's process is ended by force (`kill -9`) while it takes chunks, takes pages or ends a
//! run. The next one starts, what it holds is sound, the agent goes on by itself, and the backup
//! restores.

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use hangar_backup_protocol::{BackupKind, RunState};
use support::real::*;
use support::{settings, Agent, TempDir};

const ROOT: &str = "HB_TEST_SERVER_ROOT";
const ADDRESS: &str = "HB_TEST_SERVER_ADDRESS";

/// Not a test: the server as a process of its own, for the tests below to end by force.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the server process of the other tests in this file, which start it"]
async fn server_process() {
    let (Ok(root), Ok(address)) = (std::env::var(ROOT), std::env::var(ADDRESS)) else {
        return;
    };
    let _server = Server::start(Path::new(&root), &address).await;
    fs::write(Path::new(&root).join("listening"), b"").unwrap();
    // Ends itself should the test that started it be gone.
    tokio::time::sleep(Duration::from_secs(120)).await;
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        // TerminateProcess on Windows, SIGKILL on Unix: no last word either way.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn start_process(root: &Path, address: &str) -> Process {
    let marker = root.join("listening");
    let _ = fs::remove_file(&marker);
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "server_process", "--ignored"])
        .env(ROOT, root)
        .env(ADDRESS, address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let process = Process(child);
    for _ in 0..1200 {
        if marker.exists() {
            return process;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the server process did not start");
}

fn files_below(folder: &Path) -> usize {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    let entries = entries.flatten().map(|entry| entry.path());
    entries
        .map(|path| match path.is_dir() {
            true => files_below(&path),
            false => 1,
        })
        .sum()
}

async fn damaged(server: &Server) -> u64 {
    let check = &server.app.check;
    check.start(now_ms()).await.unwrap();
    for _ in 0..1200 {
        let status = check.status(&server.app.store).await.unwrap();
        if status.running.is_none() {
            return status.last.expect("a check went through").damaged;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the check did not end");
}

/// Ends the server's process once `reached` says so, then looks at all the next one has.
async fn killed_when(test: &str, files: u32, reached: fn(&Path) -> bool) {
    let dir = TempDir::new(test);
    let root = dir.path();
    let source = root.join("source");
    for n in 0..files {
        // Every 100th is large, so that there are chunks to interrupt as well.
        let len = if n % 500 == 0 { 3_000_000 } else { 200 };
        write(
            &source.join(format!("{n:05}.bin")),
            &noise(len, u64::from(n) + 1),
        );
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    let address = server.address.to_string();
    server.connect(root).await;
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    server.order(job).await;
    server.stop().await;

    let process = start_process(root, &address).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let data = root.join("server/data");
    let mut hit = false;
    for _ in 0..60_000 {
        if reached(&data) {
            hit = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    drop(process);
    assert!(hit, "the moment to end the server never came");

    let server = Server::start(root, &address).await;
    // The run that was cut off and the one that goes on with it; only one when the end was already
    // stored.
    let mut last = None;
    for _ in 0..3600 {
        let runs = server.app.jobs.runs(Default::default()).await.unwrap();
        let running = runs.iter().any(|run| run.state == RunState::Running);
        if !running && runs.iter().any(|run| run.state.has_snapshot()) {
            last = Some(runs);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let runs = last.expect("the agent did not go on");
    let mut expected = BTreeMap::new();
    on_disk(&source, &dir.protocol("source"), &mut expected);
    let mut snapshots = 0;
    for run in runs.iter().filter(|run| run.restorable) {
        snapshots += 1;
        assert!(
            server.read_back(run.id).await == expected,
            "snapshot {} differs",
            run.id
        );
    }
    assert!(snapshots >= 1);
    assert_eq!(damaged(&server).await, 0);
    // What the cut off run left behind does not stand in the way of deleting, or of going on.
    server.app.store.sweep().await.unwrap();
    let next = server.back_up_kind(job, BackupKind::Incremental).await;
    assert_eq!(next.state, RunState::Succeeded);
    assert!(server.read_back(next.id).await == expected);
    assert_eq!(
        files_below(&data.join("chunks/tmp")),
        0,
        "half written chunks"
    );
    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn killed_while_it_takes_chunks() {
    killed_when("killed-chunks", 1500, |data| {
        files_below(&data.join("chunks")) >= 40
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn killed_while_it_takes_pages() {
    // More than one page of 2000 entries.
    killed_when("killed-pages", 4500, |data| {
        files_below(&data.join("pages")) >= 1
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn killed_while_it_ends_a_run() {
    // The manifest is written as part of the end, before the database says so.
    killed_when("killed-end", 1500, |data| {
        files_below(&data.join("manifests")) >= 1
    })
    .await;
}
