//! Jobs, commands and runs over the network, as the web interface and an agent use them.

use std::time::{Duration, Instant};

use hangar_backup_protocol::ChunkId;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::*;

fn settings(name: &str) -> Value {
    json!({
        "name": name, "enabled": true, "paths": ["/home/me"], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null }
    })
}

/// A connected device and the admin's cookie.
struct Device {
    cookie: String,
    token: String,
    id: i64,
}

impl Server {
    async fn device(&self) -> Device {
        let cookie = self.set_up().await;
        let code = self.invite(&cookie).await.code;
        let answer = self.agent("POST", "/enroll", "", enrollment(&code)).await;
        Device {
            cookie,
            token: answer.body["token"].as_str().unwrap().to_owned(),
            id: answer.body["device_id"].as_i64().unwrap(),
        }
    }

    async fn job(&self, device: &Device) -> i64 {
        let path = format!("/devices/{}/jobs", device.id);
        let answer = self.web("POST", &path, &device.cookie, settings("Documents"));
        answer.await.body["id"].as_i64().unwrap()
    }

    async fn poll(&self, device: &Device, revision: i64) -> Answer {
        let path = format!("/poll?revision={revision}&agent_version=1");
        self.agent("GET", &path, &device.token, Value::Null).await
    }

    async fn begin(&self, device: &Device, job: i64) -> Answer {
        let body = json!({ "job_id": job, "kind": "incremental", "trigger": "manual" });
        self.agent("POST", "/runs", &device.token, body).await
    }

    async fn put_chunk(&self, device: &Device, run: i64, id: ChunkId, content: &str) -> Answer {
        let headers = format!(
            "hangar-backup-protocol: 1\r\nAuthorization: Bearer {}\r\n",
            device.token
        );
        let path = format!("/agent/v1/chunks/{id}?run_id={run}");
        self.raw("PUT", &path, &headers, content).await
    }
}

fn finish(state: &str, pages: u32) -> Value {
    json!({
        "state": state, "pages": pages, "message": null,
        "stats": {
            "files": 1, "folders": 0, "bytes": 5, "files_read": 1, "bytes_read": 5,
            "bytes_uploaded": 5, "files_skipped": 0
        },
        "warnings": [{ "path": "/home/me/x", "message": "not readable" }]
    })
}

#[tokio::test]
async fn jobs_reach_the_device_and_broken_ones_are_refused() {
    let server = Server::start("jobs").await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let config = server.poll(&device, 0).await.body["config"].clone();
    assert_eq!(config["revision"], 1);
    assert_eq!(config["jobs"][0]["id"], job);
    assert_eq!(config["jobs"][0]["paths"], json!(["/home/me"]));
    assert_eq!(server.poll(&device, 1).await.body["config"], Value::Null);

    let path = format!("/jobs/{job}");
    let change = |name: &str| server.web("PUT", &path, &device.cookie, settings(name));
    assert_eq!(change(" ").await.code(), "job");
    assert_eq!(change("Pictures").await.status, 204);
    let jobs = server
        .web("GET", "/jobs", &device.cookie, Value::Null)
        .await;
    assert_eq!(jobs.body[0]["name"], "Pictures");
    let nobody = server.web("POST", "/devices/99/jobs", &device.cookie, settings("x"));
    assert_eq!(nobody.await.status, 404);

    let remove = || server.web("DELETE", &path, &device.cookie, Value::Null);
    assert_eq!(remove().await.status, 204);
    assert_eq!(remove().await.status, 404);
    let config = server.poll(&device, 2).await.body["config"].clone();
    assert_eq!(config, json!({ "revision": 3, "jobs": [] }));
}

#[tokio::test]
async fn an_order_wakes_the_poll_and_is_repeated_until_it_is_answered() {
    let server = Server::start_in(&root("orders"), true, Duration::from_secs(60)).await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let path = format!("/jobs/{job}/run");
    let order = || server.web("POST", &path, &device.cookie, json!({ "kind": "full" }));
    let started = Instant::now();
    let (poll, ordered) = tokio::join!(server.poll(&device, 1), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        order().await
    });
    assert!(started.elapsed() < Duration::from_secs(20));
    let command = json!({
        "id": ordered.body["id"], "action": "run_job", "job_id": job, "kind": "full"
    });
    assert_eq!(poll.body["commands"], json!([command]));
    assert_eq!(
        order().await.body["id"],
        command["id"],
        "one order is enough"
    );
    assert_eq!(
        server.poll(&device, 1).await.body["commands"],
        json!([command])
    );

    let answer = |path: String| {
        let server = &server;
        let token = &device.token;
        async move {
            server
                .agent("POST", &path, token, json!({ "result": "done" }))
                .await
        }
    };
    let path = format!("/commands/{}/result", command["id"]);
    assert_eq!(answer(path.clone()).await.status, 204);
    assert_eq!(answer(path).await.status, 204, "a repeated answer is fine");
    assert_eq!(answer("/commands/99/result".into()).await.status, 404);
    let path = format!("/commands/{}", command["id"]);
    let status = server.web("GET", &path, &device.cookie, Value::Null).await;
    assert_eq!(status.body["result"], json!({ "result": "done" }));
}

#[tokio::test]
async fn a_second_poll_ends_the_first_and_a_removed_device_gets_nothing() {
    let server = Server::start_in(&root("polls"), true, Duration::from_secs(60)).await;
    let device = server.device().await;
    let started = Instant::now();
    let pause = || tokio::time::sleep(Duration::from_millis(300));
    let path = format!("/devices/{}", device.id);
    let (first, second, removed) = tokio::join!(
        server.poll(&device, 0),
        async {
            pause().await;
            server.poll(&device, 0).await
        },
        async {
            pause().await;
            pause().await;
            let remove = server.web("DELETE", &path, &device.cookie, Value::Null);
            remove.await
        }
    );
    assert_eq!(
        (first.status, second.status, removed.status),
        (200, 401, 204)
    );
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn a_run_goes_from_the_order_to_the_history() {
    let server = Server::start("run").await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let started = server.begin(&device, job).await;
    assert_eq!(started.status, 200);
    // Nothing to compare with yet, and the agent is told so.
    assert_eq!(
        (&started.body["kind"], &started.body["baseline"]),
        (&json!("full"), &Value::Null)
    );
    assert!(started.body["chunk_seed"].is_u64());
    assert_eq!(server.begin(&device, 99).await.status, 404);

    let path = format!("/jobs/{job}/run");
    let order = server.web("POST", &path, &device.cookie, json!({ "kind": "full" }));
    assert_eq!(order.await.code(), "already_running");
    let run = started.body["run_id"].as_i64().unwrap();
    let id = ChunkId::of(b"hello");
    let agent = |method: &'static str, path: String, body: Value| {
        let server = &server;
        let token = &device.token;
        async move { server.agent(method, &path, token, body).await }
    };
    let query = json!({ "run_id": run, "ids": [id] });
    let missing = agent("POST", "/chunks/missing".into(), query.clone()).await;
    assert_eq!(missing.body["ids"], json!([id]));
    assert_eq!(
        server.put_chunk(&device, run, id, "other").await.code(),
        "chunk"
    );
    assert_eq!(
        server.put_chunk(&device, run, id, "hello").await.status,
        204
    );
    let missing = agent("POST", "/chunks/missing".into(), query).await;
    assert_eq!(missing.body["ids"], json!([]));

    let entry = json!({
        "path": "/home/me/a.txt", "modified_ns": 1, "mode": 420,
        "kind": { "type": "file", "size": 5, "chunks": [{ "id": id, "len": 5 }] }
    });
    let folder = json!({ "path": "/home/me", "modified_ns": 1, "kind": { "type": "directory" } });
    let page = json!({ "page": 0, "entries": [folder, entry] });
    let entries = format!("/runs/{run}/entries");
    assert_eq!(agent("POST", entries, page).await.status, 204);

    let stats = finish("succeeded", 1)["stats"].clone();
    let progress = json!({ "stats": stats, "current_path": "/home/me/a.txt" });
    let path = format!("/runs/{run}/progress");
    let answer = agent("POST", path.clone(), progress.clone()).await;
    assert_eq!(answer.body["cancel"], false);
    let details = || {
        let path = format!("/runs/{run}");
        let server = &server;
        let cookie = &device.cookie;
        async move { server.web("GET", &path, cookie, Value::Null).await.body }
    };
    let running = details().await;
    assert_eq!(
        (&running["state"], &running["current_path"]),
        (&json!("running"), &json!("/home/me/a.txt"))
    );
    let cancel = format!("/runs/{run}/cancel");
    let answer = server
        .web("POST", &cancel, &device.cookie, Value::Null)
        .await;
    assert_eq!(answer.status, 204);
    assert_eq!(agent("POST", path, progress).await.body["cancel"], true);

    // It was done before it heard of that.
    let path = format!("/runs/{run}/finish");
    let incomplete = agent("POST", path.clone(), finish("succeeded", 2)).await;
    assert_eq!(
        (incomplete.status, incomplete.code()),
        (422, "pages_missing")
    );
    assert_eq!(
        agent("POST", path, finish("succeeded", 1)).await.status,
        204
    );
    let ended = details().await;
    assert_eq!(
        (&ended["state"], &ended["restorable"]),
        (&json!("warnings"), &json!(true))
    );
    assert_eq!(ended["current_path"], Value::Null);
    assert_eq!(ended["warnings"][0]["path"], "/home/me/x");
    let path = format!("/runs?job_id={job}&limit=5");
    let list = server.web("GET", &path, &device.cookie, Value::Null).await;
    assert_eq!(list.body.as_array().unwrap().len(), 1);
    assert_eq!(list.body[0]["job_name"], "Documents");
    let before = format!("/runs?before={run}");
    let older = server.web("GET", &before, &device.cookie, Value::Null);
    assert_eq!(older.await.body, json!([]));
}

#[tokio::test]
async fn an_incremental_run_asks_for_the_files_of_the_last_backup() {
    let server = Server::start("earlier").await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let first = server.begin(&device, job).await.body["run_id"].clone();
    let file = json!({
        "path": "/home/me/a", "modified_ns": 1, "changed_ns": 2,
        "kind": { "type": "file", "size": 0, "chunks": [] }
    });
    let folder = json!({ "path": "/home/me", "modified_ns": 1, "kind": { "type": "directory" } });
    let page = json!({ "page": 0, "entries": [folder, file] });
    let post = |path: String, body: Value| {
        let server = &server;
        let token = &device.token;
        async move { server.agent("POST", &path, token, body).await }
    };
    let sent = post(format!("/runs/{first}/entries"), page).await;
    assert_eq!(sent.status, 204);
    let ended = post(format!("/runs/{first}/finish"), finish("succeeded", 1)).await;
    assert_eq!(ended.status, 204);

    let second = server.begin(&device, job).await.body;
    assert_eq!(
        (&second["kind"], &second["baseline"], &second["resumes"]),
        (&json!("incremental"), &first, &Value::Null)
    );
    let run = &second["run_id"];
    let get = |path: String| {
        let server = &server;
        let token = &device.token;
        async move { server.agent("GET", &path, token, Value::Null).await }
    };
    let answer = get(format!("/runs/{run}/earlier/{first}?page=0")).await;
    assert_eq!(
        answer.body,
        json!({ "page": 0, "entries": [file], "next_page": null })
    );
    assert_eq!(
        get(format!("/runs/{run}/earlier/99?page=0")).await.status,
        404
    );
    assert_eq!(
        get(format!("/runs/{first}/earlier/{first}?page=0"))
            .await
            .status,
        409
    );

    // The admin cancels it, the line breaks, and the agent wants to try again.
    let cancel = format!("/runs/{run}/cancel");
    let answer = server
        .web("POST", &cancel, &device.cookie, Value::Null)
        .await;
    assert_eq!(answer.status, 204);
    let again = json!({ "job_id": job, "kind": "full", "trigger": "manual", "after": run });
    assert_eq!(post("/runs".into(), again).await.code(), "cancelled");
}

#[tokio::test]
async fn uploads_without_or_beyond_a_length_are_refused() {
    let server = Server::start_in(&root("lengths"), false, Duration::ZERO).await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let run = server.begin(&device, job).await.body["run_id"]
        .as_i64()
        .unwrap();
    // Only the head: what is refused is not even read.
    for (length, status) in [("Content-Length: 4194305\r\n", "413"), ("", "411")] {
        let request = format!(
            "PUT /agent/v1/chunks/{}?run_id={run} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
             hangar-backup-protocol: 1\r\nAuthorization: Bearer {}\r\n{length}\r\n",
            ChunkId::of(b"x"),
            device.token
        );
        let mut stream = TcpStream::connect(server.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}")),
            "{answer}"
        );
    }
    let largest = "x".repeat(4 * 1024 * 1024);
    let id = ChunkId::of(largest.as_bytes());
    assert_eq!(
        server.put_chunk(&device, run, id, &largest).await.status,
        204
    );
    let ids = vec![id; 1001];
    let query = json!({ "run_id": run, "ids": ids });
    let answer = server
        .agent("POST", "/chunks/missing", &device.token, query)
        .await;
    assert_eq!(answer.status, 413);
}

#[tokio::test]
async fn silent_runs_and_forgotten_orders_end_by_themselves() {
    let server = Server::start("tidy").await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let path = format!("/jobs/{job}/run");
    let order = server.web("POST", &path, &device.cookie, json!({ "kind": "full" }));
    let order = order.await.body["id"].as_i64().unwrap();
    let run = server.begin(&device, job).await.body["run_id"]
        .as_i64()
        .unwrap();
    let state = || async {
        let path = format!("/runs/{run}");
        let run = server.web("GET", &path, &device.cookie, Value::Null).await;
        let path = format!("/commands/{order}");
        let order = server.web("GET", &path, &device.cookie, Value::Null).await;
        (run.body["state"].clone(), order.body["result"].clone())
    };
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let minute = 60 * 1000;
    server.app.tidy(now + 9 * minute).await;
    assert_eq!(state().await, (json!("running"), Value::Null));
    server.app.tidy(now + 11 * minute).await;
    assert_eq!(state().await, (json!("failed"), Value::Null));
    server.app.tidy(now + 25 * 60 * minute).await;
    assert_eq!(state().await.1["result"], "failed");
}

#[tokio::test]
async fn a_run_that_was_replaced_shows_no_path_any_more() {
    let server = Server::start("paths").await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let first = server.begin(&device, job).await.body["run_id"].clone();
    let progress = json!({
        "stats": finish("failed", 0)["stats"], "current_path": "/home/me/secret"
    });
    let path = format!("/runs/{first}/progress");
    let answer = server.agent("POST", &path, &device.token, progress).await;
    assert_eq!(answer.status, 200);
    server.begin(&device, job).await;
    let list = server
        .web("GET", "/runs", &device.cookie, Value::Null)
        .await;
    assert_eq!(
        (&list.body[1]["id"], &list.body[1]["state"]),
        (&first, &json!("failed"))
    );
    assert_eq!(list.body[1]["current_path"], Value::Null);
}

#[tokio::test]
async fn a_body_without_a_run_is_not_even_read() {
    let server = Server::start_in(&root("no-run"), false, Duration::ZERO).await;
    let device = server.device().await;
    for path in ["/runs/7/entries", "/chunks/{id}?run_id=7"] {
        let path = path.replace("{id}", &ChunkId::of(b"x").to_string());
        let method = if path.starts_with("/runs") {
            "POST"
        } else {
            "PUT"
        };
        let request = format!(
            "{method} /agent/v1{path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
             hangar-backup-protocol: 1\r\nAuthorization: Bearer {}\r\nContent-Length: 4000000\r\n\r\n",
            device.token
        );
        let mut stream = TcpStream::connect(server.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        let read = stream.read_to_string(&mut answer);
        let read = tokio::time::timeout(Duration::from_secs(5), read).await;
        read.expect("the server waits for the body").unwrap();
        assert!(answer.starts_with("HTTP/1.1 409"), "{answer}");
    }
}

#[tokio::test]
async fn the_server_looks_for_silent_runs_by_itself() {
    let server = Server::start_changed("house", |app| {
        app.housekeeping = Duration::from_millis(50);
    })
    .await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let run = server.begin(&device, job).await.body["run_id"].clone();
    sqlx::query("UPDATE runs SET sign_ms = 0")
        .execute(&server.app.store.pool())
        .await
        .unwrap();
    let path = format!("/runs/{run}");
    for _ in 0..100 {
        let run = server.web("GET", &path, &device.cookie, Value::Null).await;
        if run.body["state"] == "failed" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the run is still running");
}
