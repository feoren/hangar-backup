//! A disk that fills up while a run stores its chunks, pages, report or database rows: what is on
//! the disk is complete or absent, the run is no success, and the error names neither a file nor a
//! key. The disk is made full by `store::faults`, not for real.

use std::fs;
use std::path::Path;

use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::{ChunkId, RunState, Warning, MAX_PATH_BYTES, MAX_WARNINGS};
use hangar_backup_server::store::faults::{fill_disk, free_disk, take_files};
use hangar_backup_server::store::{ObjectError, RunOf, Store, StoreError};
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::{root, Server};

/// Content that does not shrink much when compressed.
fn content(seed: u8, len: usize) -> Vec<u8> {
    let mut state = u32::from(seed).wrapping_mul(2_654_435_761) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn files_below(folder: &Path) -> usize {
    let mut count = 0;
    for entry in fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            count += files_below(&entry.path());
        } else {
            count += 1;
        }
    }
    count
}

async fn state(store: &Store, run: RunOf) -> String {
    sqlx::query_scalar("SELECT state FROM runs WHERE id = ?")
        .bind(run.run)
        .fetch_one(&store.pool())
        .await
        .unwrap()
}

/// No folder, no object name, no hex of a key or a hash.
fn names_nothing(message: &str, folders: &Folders) {
    let root = folders.0.to_string_lossy().replace('\\', "/");
    let plain = message.replace('\\', "/");
    assert!(!plain.contains(&root), "{message}");
    assert!(!plain.contains("/data"), "{message}");
    let longest_hex = message
        .split(|c: char| !c.is_ascii_hexdigit())
        .map(str::len)
        .max()
        .unwrap_or(0);
    assert!(longest_hex < 16, "{message}");
}

#[tokio::test]
async fn a_chunk_cut_off_by_a_full_disk_leaves_nothing_and_no_snapshot() {
    let folders = Folders::new("full-chunk");
    let mut store = folders.open().await.unwrap();
    // Only the injected fault counts, not what this machine has free.
    store.set_reserve(0);
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let (first, second) = (content(1, 300_000), content(2, 300_000));
    put(&store, run, &first).await.unwrap();
    let chunks = folders.data().join("chunks");
    let before = files_below(&chunks);

    fill_disk(&chunks, 100_000);
    let error = put(&store, run, &second).await.unwrap_err();
    assert!(error.is_disk_full(), "{error:?}");
    assert!(matches!(error, StoreError::Object(ObjectError::NoSpace)));
    names_nothing(&error.to_string(), &folders);
    assert_eq!(files_below(&chunks), before, "a part of the chunk stayed");
    assert_eq!(files_below(&chunks.join("tmp")), 0);

    // The page that names it, and with it the snapshot, cannot be stored.
    let mut entries = home();
    entries.push(file("/home/me/a", &[&first]));
    entries.push(file("/home/me/b", &[&second]));
    let refused = store.put_page(run, 0, entries.clone()).await.unwrap_err();
    assert!(matches!(refused, StoreError::ChunksMissing), "{refused:?}");
    let ended = store.finish_run(run, end(RunState::Succeeded, 1)).await;
    assert!(
        matches!(ended, Err(StoreError::PagesMissing(_))),
        "{ended:?}"
    );
    assert_eq!(state(&store, run).await, "running");

    // Once there is room the same run goes on, and its backup restores.
    free_disk(&chunks);
    put(&store, run, &second).await.unwrap();
    store.put_page(run, 0, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    assert_eq!(state(&store, run).await, "succeeded");
    assert_eq!(read_back(&store, run.run).await, [first, second]);
}

#[tokio::test]
async fn a_page_cut_off_by_a_full_disk_leaves_nothing() {
    let folders = Folders::new("full-page");
    let mut store = folders.open().await.unwrap();
    store.set_reserve(0);
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let mut entries = home();
    for index in 0..200 {
        let bytes = content(index as u8, 50 + index);
        put(&store, run, &bytes).await.unwrap();
        entries.push(file(&format!("/home/me/{index:05}"), &[&bytes]));
    }
    let pages = folders.data().join("pages");
    let before = files_below(&pages);
    fill_disk(&pages, 64);
    let error = store.put_page(run, 0, entries.clone()).await.unwrap_err();
    assert!(error.is_disk_full(), "{error:?}");
    names_nothing(&error.to_string(), &folders);
    assert_eq!(files_below(&pages), before);
    let ended = store.finish_run(run, end(RunState::Succeeded, 1)).await;
    assert!(
        matches!(ended, Err(StoreError::PagesMissing(_))),
        "{ended:?}"
    );

    free_disk(&pages);
    store.put_page(run, 0, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    assert_eq!(read_back(&store, run.run).await.len(), 200);
}

/// The free space looked large enough, and then the disk filled up all the same: the end of the
/// run is stored without its long list, as when the reserve is reached.
#[tokio::test]
async fn a_report_too_large_for_the_disk_left_keeps_its_message() {
    let folders = Folders::new("full-report");
    let mut store = folders.open().await.unwrap();
    store.set_reserve(0);
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let pages = folders.data().join("pages");
    fill_disk(&pages, 200);
    let failed = FinishRun {
        warnings: (0..MAX_WARNINGS)
            .map(|index| Warning {
                path: format!("/home/me/{index}/{}", "x".repeat(MAX_PATH_BYTES / 4)),
                message: format!("unreadable {index}"),
                reason: None,
            })
            .collect(),
        message: Some("the disk is full".into()),
        ..end(RunState::Failed, 0)
    };
    store.finish_run(run, failed).await.unwrap();
    free_disk(&pages);
    assert_eq!(state(&store, run).await, "failed");
    let report = store.report(run.run).await.unwrap();
    assert!(report.warnings.is_empty());
    assert_eq!(report.message.as_deref(), Some("the disk is full"));
}

#[tokio::test]
async fn a_full_database_takes_no_chunk_and_the_run_goes_on_once_there_is_room() {
    let folders = Folders::new("full-database");
    let mut store = folders.open().await.unwrap();
    store.set_reserve(0);
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let mut entries = home();
    // Enough rows that the database has to grow.
    let mut contents = Vec::new();
    for index in 0..1000 {
        let bytes = content((index % 251) as u8, 40 + index);
        contents.push(bytes);
    }
    let first = &contents[..500];
    for bytes in first {
        put(&store, run, bytes).await.unwrap();
    }
    for (index, bytes) in first.iter().enumerate() {
        entries.push(file(&format!("/home/me/{index:05}"), &[bytes]));
    }
    store.put_page(run, 0, entries).await.unwrap();

    store.fill_database(true).await.unwrap();
    let mut refused = None;
    for bytes in &contents[500..] {
        if let Err(error) = put(&store, run, bytes).await {
            refused = Some(error);
            break;
        }
    }
    let error = refused.expect("the database never filled up");
    assert!(error.is_disk_full(), "{error:?}");
    names_nothing(&error.to_string(), &folders);
    assert_eq!(state(&store, run).await, "running");

    store.fill_database(false).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    assert_eq!(read_back(&store, run.run).await.len(), 500);
}

/// What the agent hears: 507 `disk_full`, which it does not ask again, in words without a name.
#[tokio::test]
async fn the_agent_hears_that_the_disk_is_full_and_nothing_else() {
    let folder = root("full-disk-http");
    let server = Server::start_in(&folder, true, std::time::Duration::from_millis(50)).await;
    let cookie = server.set_up().await;
    let code = server.invite(&cookie).await.code;
    let device = server
        .agent("POST", "/enroll", "", common::enrollment(&code))
        .await
        .body;
    let token = device["token"].as_str().unwrap();
    let settings = json!({
        "name": "Documents", "enabled": true, "paths": ["/home/me"], "excludes": [],
        "schedules": [], "retention": { "keep_last": null, "keep_days": null }
    });
    let path = format!("/devices/{}/jobs", device["device_id"]);
    let job = server.web("POST", &path, &cookie, settings).await.body["id"].clone();
    let start = json!({ "job_id": job, "kind": "full", "trigger": "manual" });
    let run = server.agent("POST", "/runs", token, start).await.body["run_id"].clone();

    let chunks = folder.join("data").join("chunks");
    fill_disk(&chunks, 10);
    let bytes = "secret file content ".repeat(100);
    let id = ChunkId::of(bytes.as_bytes());
    let headers = format!("hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n");
    let path = format!("/agent/v1/chunks/{id}?run_id={run}");
    let answer = server.raw("PUT", &path, &headers, &bytes).await;
    free_disk(&chunks);
    assert_eq!((answer.status, answer.code()), (507, "disk_full"));
    let message = answer.body["message"].as_str().unwrap();
    assert!(!message.contains(&id.to_string()));
    assert!(!message.contains("data"), "{message}");
    assert_eq!(files_below(&chunks.join("tmp")), 0);
    let missing = json!({ "run_id": run, "ids": [id] });
    let asked = server
        .agent("POST", "/chunks/missing", token, missing)
        .await;
    assert_eq!(asked.body["ids"], Value::from(vec![id.to_string()]));
    server.stop().await;
}

/// Bytes are free, but the file system can make no more files (`files::has_room_for_files`).
#[tokio::test]
async fn a_disk_without_room_for_more_files_is_full() {
    let folders = Folders::new("full-files");
    let mut store = folders.open().await.unwrap();
    store.set_reserve(1);
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"before").await.unwrap();
    take_files(&folders.data(), false);
    let error = put(&store, run, b"after").await.unwrap_err();
    assert!(error.is_disk_full(), "{error:?}");
    names_nothing(&error.to_string(), &folders);
    let list = [home(), vec![file("/home/me/a", &[b"before"])]].concat();
    let error = store.put_page(run, 0, list.clone()).await.unwrap_err();
    assert!(error.is_disk_full(), "{error:?}");
    // That it is full still fits: the reserve is for this.
    let mut failed = end(RunState::Failed, 0);
    failed.message = Some("the server is full".into());
    store.finish_run(run, failed).await.unwrap();
    assert_eq!(state(&store, run).await, "failed");
    let report = store.report(run.run).await.unwrap();
    assert_eq!(report.message.as_deref(), Some("the server is full"));

    take_files(&folders.data(), true);
    let run = start(&store, job).await;
    put(&store, run, b"after").await.unwrap();
}
