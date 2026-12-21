//! A chunk found damaged in the middle of a file: neither the browser nor a restoring agent may end
//! up with something that looks like the whole file.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use hangar_backup_protocol::ChunkId;
use serde_json::{json, Value};

mod common;
use common::*;

const CHUNK_BYTES: usize = 200_000;

/// Three chunks that hardly shrink when compressed, in ASCII: the helper sends text.
fn contents() -> [Vec<u8>; 3] {
    [1u32, 2, 3].map(|seed| {
        let mut state = seed.wrapping_mul(2_654_435_761) | 1;
        (0..CHUNK_BYTES)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8 & 0x7f
            })
            .collect()
    })
}

fn chunk_files(data: &Path) -> HashSet<PathBuf> {
    let mut files = HashSet::new();
    for folder in fs::read_dir(data.join("chunks")).unwrap() {
        let folder = folder.unwrap();
        if folder.file_name() == "tmp" {
            continue;
        }
        for file in fs::read_dir(folder.path()).unwrap() {
            files.insert(file.unwrap().path());
        }
    }
    files
}

struct Setup {
    server: Server,
    cookie: String,
    token: String,
    snapshot: i64,
    contents: [Vec<u8>; 3],
}

/// A snapshot of `/home/me/big` in three chunks, the middle one damaged on the disk.
async fn setup(test: &str) -> Setup {
    let folder = root(test);
    let server = Server::start_in(&folder, true, std::time::Duration::from_millis(50)).await;
    let cookie = server.set_up().await;
    let code = server.invite(&cookie).await.code;
    let device = server.agent("POST", "/enroll", "", enrollment(&code)).await;
    let token = device.body["token"].as_str().unwrap().to_owned();
    let settings = json!({
        "name": "Documents", "enabled": true, "paths": ["/home/me"], "excludes": [],
        "schedules": [], "retention": { "keep_last": null, "keep_days": null }
    });
    let path = format!("/devices/{}/jobs", device.body["device_id"]);
    let job = server.web("POST", &path, &cookie, settings).await.body["id"].clone();
    let start = json!({ "job_id": job, "kind": "full", "trigger": "manual" });
    let run = server.agent("POST", "/runs", &token, start).await;
    let snapshot = run.body["run_id"].as_i64().unwrap();

    let contents = contents();
    let data = folder.join("data");
    let headers = format!("hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n");
    let mut middle = None;
    for (index, content) in contents.iter().enumerate() {
        let before = chunk_files(&data);
        let id = ChunkId::of(content);
        let path = format!("/agent/v1/chunks/{id}?run_id={snapshot}");
        let request = String::from_utf8(content.clone()).unwrap();
        assert_eq!(
            server.raw("PUT", &path, &headers, &request).await.status,
            204
        );
        if index == 1 {
            let added: Vec<_> = chunk_files(&data).difference(&before).cloned().collect();
            assert_eq!(added.len(), 1);
            middle = added.into_iter().next();
        }
    }
    let chunks: Vec<Value> = contents
        .iter()
        .map(|content| json!({ "id": ChunkId::of(content), "len": content.len() }))
        .collect();
    let entries = json!([
        { "path": "/home/me", "modified_ns": 1, "kind": { "type": "directory" } },
        {
            "path": "/home/me/big", "modified_ns": 1, "mode": 420,
            "kind": { "type": "file", "size": 3 * CHUNK_BYTES, "chunks": chunks }
        }
    ]);
    let page = json!({ "page": 0, "entries": entries });
    let path = format!("/runs/{snapshot}/entries");
    assert_eq!(server.agent("POST", &path, &token, page).await.status, 204);
    let stats = json!({
        "files": 1, "folders": 1, "bytes": 3 * CHUNK_BYTES, "files_read": 1,
        "bytes_read": 3 * CHUNK_BYTES, "bytes_uploaded": 3 * CHUNK_BYTES, "files_skipped": 0
    });
    let finish = json!({
        "state": "succeeded", "pages": 1, "stats": stats, "warnings": [], "message": null
    });
    let path = format!("/runs/{snapshot}/finish");
    assert_eq!(
        server.agent("POST", &path, &token, finish).await.status,
        204
    );

    // Same length, other bytes: only opening it shows the damage.
    let middle = middle.unwrap();
    let length = fs::metadata(&middle).unwrap().len() as usize;
    fs::write(&middle, vec![0x5a; length]).unwrap();
    Setup {
        server,
        cookie,
        token,
        snapshot,
        contents,
    }
}

#[tokio::test]
async fn a_download_breaks_off_where_the_damage_is() {
    let setup = setup("damaged-download").await;
    let path = format!(
        "/api/v1/snapshots/{}/file?path=/home/me/big",
        setup.snapshot
    );
    let headers = format!("Cookie: {}\r\n", setup.cookie);
    let answer = setup.server.raw("GET", &path, &headers, "").await;
    // The first chunk was sound, so the answer had begun.
    assert_eq!(answer.status, 200);
    let promised: usize = answer.header("content-length").unwrap().parse().unwrap();
    assert_eq!(promised, 3 * CHUNK_BYTES);
    assert!(answer.header("transfer-encoding").is_none());
    let received = answer.bytes.len();
    assert!(received < promised, "the whole file arrived");
    assert!(received <= 2 * CHUNK_BYTES, "{received}");
    let sound = received.min(CHUNK_BYTES);
    assert_eq!(answer.bytes[..sound], setup.contents[0][..sound]);
    setup.server.stop().await;
}

#[tokio::test]
async fn a_restoring_agent_gets_whole_chunks_or_an_error() {
    let setup = setup("damaged-restore").await;
    let order = json!({
        "device_id": null, "paths": ["/home/me/big"], "target": { "type": "original" },
        "existing": "keep"
    });
    let path = format!("/snapshots/{}/restore", setup.snapshot);
    let ordered = setup.server.web("POST", &path, &setup.cookie, order).await;
    let command = ordered.body["id"].clone();
    let answers: Vec<Answer> = {
        let mut answers = Vec::new();
        for content in &setup.contents {
            let id = ChunkId::of(content);
            let path = format!("/commands/{command}/chunks/{id}?page=0");
            answers.push(
                setup
                    .server
                    .agent("GET", &path, &setup.token, Value::Null)
                    .await,
            );
        }
        answers
    };
    assert_eq!(answers[0].status, 200);
    assert_eq!(answers[0].bytes, setup.contents[0]);
    assert_eq!((answers[1].status, answers[1].code()), (410, "damaged"));
    assert!(!answers[1]
        .text
        .contains(&ChunkId::of(&setup.contents[1]).to_string()));
    assert_eq!(answers[2].status, 200);
    assert_eq!(answers[2].bytes, setup.contents[2]);
    setup.server.stop().await;
}
