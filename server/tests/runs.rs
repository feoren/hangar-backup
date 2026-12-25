//! Jobs, commands and runs over the network, as the web interface and an agent use them.

use std::time::{Duration, Instant};

use hangar_backup_protocol::{ChunkId, RunStats};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::backups::add_job;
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
            "bytes_uploaded": 5, "files_skipped": 1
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
    // A job keeps to its method.
    let mut other = settings("Pictures");
    other["method"] = "differential".into();
    let switch = server.web("PUT", &path, &device.cookie, other);
    assert_eq!(switch.await.code(), "method");
    let run = format!("{path}/run");
    for (kind, status) in [("differential", 409), ("incremental", 200)] {
        let order = server.web("POST", &run, &device.cookie, json!({ "kind": kind }));
        assert_eq!(order.await.status, status, "{kind}");
    }
    let nobody = server.web("POST", "/devices/99/jobs", &device.cookie, settings("x"));
    assert_eq!(nobody.await.status, 404);

    let remove = || server.web("DELETE", &path, &device.cookie, Value::Null);
    assert_eq!(remove().await.status, 204);
    assert_eq!(remove().await.status, 404);
    let config = server.poll(&device, 2).await.body["config"].clone();
    assert_eq!(
        (&config["revision"], &config["jobs"]),
        (&json!(3), &json!([]))
    );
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

    // An agent that still knows the job with both kinds gets the one the job has now.
    let order = json!({ "job_id": job, "kind": "differential", "trigger": "schedule" });
    let other = post("/runs".into(), order).await;
    assert_eq!(
        (other.status, &other.body["kind"]),
        (200, &json!("incremental"))
    );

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

#[tokio::test]
async fn the_device_lists_a_folder_while_the_admin_waits() {
    let server = Server::start_changed("browse", |app| {
        app.browse_wait = Duration::from_millis(400);
    })
    .await;
    let device = server.device().await;
    let browse = |folder: Value| {
        let path = format!("/devices/{}/browse", device.id);
        let (server, cookie) = (&server, &device.cookie);
        async move {
            server
                .web("POST", &path, cookie, json!({ "path": folder }))
                .await
        }
    };
    let answer_with = |action: Value, result: Value| {
        let (server, device) = (&server, &device);
        async move {
            for _ in 0..100 {
                let commands = server.poll(device, 0).await.body["commands"].clone();
                if let Some(command) = commands.get(0) {
                    let id = command["id"].clone();
                    let mut expected = action.clone();
                    expected["id"] = id.clone();
                    assert_eq!(*command, expected);
                    let path = format!("/commands/{id}/result");
                    let sent = server.agent("POST", &path, &device.token, result).await;
                    assert_eq!(sent.status, 204);
                    return id;
                }
            }
            panic!("no command came");
        }
    };
    let entry = json!({ "path": "/home/me", "name": "me", "is_folder": true, "size": null });
    let (listed, command) = tokio::join!(
        browse(json!("/home")),
        answer_with(
            json!({ "action": "browse", "path": "/home" }),
            json!({ "result": "browsed", "entries": [entry], "more": false })
        )
    );
    assert_eq!(listed.body, json!({ "entries": [entry], "more": false }));
    let path = format!("/commands/{command}");
    let kept = server.web("GET", &path, &device.cookie, Value::Null).await;
    assert_eq!(kept.status, 404, "nobody needs the list any more");

    let (refused, _) = tokio::join!(
        browse(Value::Null),
        answer_with(
            json!({ "action": "browse", "path": null }),
            json!({ "result": "failed", "message": "no access to /home/me/secret" })
        )
    );
    assert_eq!((refused.status, refused.code()), (409, "not_listed"));

    let silent = browse(json!("/home")).await;
    assert_eq!((silent.status, silent.code()), (504, "silent"));
    assert_eq!(server.poll(&device, 0).await.body["commands"], json!([]));
    for path in ["relative", "C:/Users", "/a/../b"] {
        assert_eq!(browse(json!(path)).await.status, 422, "{path}");
    }
    let anywhere = json!({ "path": null });
    let nobody = server.web("POST", "/devices/99/browse", &device.cookie, anywhere);
    assert_eq!(nobody.await.status, 404);
}

#[tokio::test]
async fn a_folder_nobody_waits_for_any_more_is_not_listed() {
    let server = Server::start_changed("browse-gone", |app| {
        app.browse_wait = Duration::from_secs(60);
    })
    .await;
    let device = server.device().await;
    let path = format!("/devices/{}/browse", device.id);
    let body = json!({ "path": "/home" });
    let browse = || server.web("POST", &path, &device.cookie, body.clone());
    let mut command = Value::Null;
    tokio::select! {
        _ = browse() => panic!("answered by nobody"),
        () = async {
            while command.is_null() {
                command = server.poll(&device, 1).await.body["commands"][0]["id"].clone();
            }
        } => {}
    }
    // The connection is gone with the request.
    for _ in 0..100 {
        if server.poll(&device, 1).await.body["commands"] == json!([]) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let result = json!({ "result": "browsed", "entries": [], "more": false });
    let path = format!("/commands/{command}/result");
    let late = server.agent("POST", &path, &device.token, result).await;
    assert_eq!(late.status, 404);

    // Nor does one hold up the server's end.
    let started = Instant::now();
    let (silent, ()) = tokio::join!(browse(), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.app.stopping.send_replace(true);
    });
    assert_eq!(silent.code(), "silent");
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[tokio::test]
async fn an_order_waits_until_the_backup_begins_unless_it_is_withdrawn() {
    let server = Server::start("waiting").await;
    let device = server.device().await;
    let job = server.job(&device).await;
    let web = |method, path: String, body| {
        let (server, cookie) = (&server, &device.cookie);
        async move { server.web(method, &path, cookie, body).await }
    };
    let waiting = || async {
        let overview = web("GET", "/overview".into(), Value::Null).await;
        overview.body["waiting"].clone()
    };
    let done = |id: i64| {
        let (server, token) = (&server, &device.token);
        async move {
            let path = format!("/commands/{id}/result");
            let answer = json!({ "result": "done" });
            server.agent("POST", &path, token, answer).await
        }
    };
    for withdrawn in [false, true] {
        let order = web(
            "POST",
            format!("/jobs/{job}/run"),
            json!({ "kind": "full" }),
        )
        .await;
        let id = order.body["id"].as_i64().unwrap();
        let mut expected =
            json!([{ "command_id": id, "job_id": job, "kind": "full", "taken": false }]);
        assert_eq!(waiting().await, expected);
        let path = format!("/poll?revision=1&agent_version=0.1.0&working={id}");
        let poll = server.agent("GET", &path, &device.token, Value::Null);
        assert_eq!(poll.await.status, 200);
        expected[0]["taken"] = true.into();
        assert_eq!(waiting().await, expected);
        if withdrawn {
            let cancel = web("POST", format!("/commands/{id}/cancel"), Value::Null);
            assert_eq!(cancel.await.status, 204);
            assert_eq!(done(id).await.code(), "over", "the device must not begin");
        } else {
            assert_eq!(done(id).await.status, 204);
        }
        assert_eq!(waiting().await, json!([]));
    }
}

#[tokio::test]
async fn an_order_that_cannot_be_read_does_not_hold_up_the_others() {
    let server = Server::start("damaged-order").await;
    let device = server.device().await;
    let mut orders = Vec::new();
    for _ in 0..2 {
        let job = server.job(&device).await;
        let path = format!("/jobs/{job}/run");
        let order = server.web("POST", &path, &device.cookie, json!({ "kind": "full" }));
        orders.push(order.await.body["id"].clone());
    }
    sqlx::query("UPDATE commands SET action = x'00' WHERE id = ?")
        .bind(orders[0].as_i64())
        .execute(&server.app.store.pool())
        .await
        .unwrap();
    let commands = server.poll(&device, 0).await.body["commands"].clone();
    assert_eq!(commands.as_array().unwrap().len(), 1);
    assert_eq!(commands[0]["id"], orders[1]);
    server.app.tidy(0).await;
    for (order, result) in orders.iter().zip([json!("failed"), Value::Null]) {
        let path = format!("/commands/{order}");
        let status = server.web("GET", &path, &device.cookie, Value::Null).await;
        assert_eq!(status.body["result"]["result"], result);
    }
    // A device that took the order before hears that it is over and goes on with the next one.
    let path = format!("/commands/{}/result", orders[0]);
    let begins = server.agent("POST", &path, &device.token, json!({ "result": "done" }));
    assert_eq!(begins.await.code(), "over");
}

#[tokio::test]
async fn the_overview_tells_how_every_job_stands() {
    let server = Server::start("overview").await;
    let device = server.device().await;
    let overview = || async {
        let answer = server.web("GET", "/overview", &device.cookie, Value::Null);
        answer.await.body
    };
    let empty = overview().await;
    assert_eq!(
        (&empty["snapshots"], &empty["latest"]),
        (&json!(0), &json!([]))
    );
    assert!(empty["free_bytes"].as_u64().unwrap() > 0);

    let (one, other) = (server.job(&device).await, server.job(&device).await);
    let end = |run: Value, state: &'static str, pages: u32| {
        let (server, token) = (&server, &device.token);
        async move {
            if pages == 1 {
                let folder = json!({
                    "path": "/home/me", "modified_ns": 1, "kind": { "type": "directory" }
                });
                let page = json!({ "page": 0, "entries": [folder] });
                let path = format!("/runs/{run}/entries");
                assert_eq!(server.agent("POST", &path, token, page).await.status, 204);
            }
            let path = format!("/runs/{run}/finish");
            let sent = server
                .agent("POST", &path, token, finish(state, pages))
                .await;
            assert_eq!(sent.status, 204);
        }
    };
    let mut runs = Vec::new();
    for (state, pages) in [("succeeded", 1), ("failed", 0)] {
        let run = server.begin(&device, one).await.body["run_id"].clone();
        end(run.clone(), state, pages).await;
        runs.push(run);
    }
    let running = server.begin(&device, other).await.body["run_id"].clone();
    let full = overview().await;
    let restorable = |overview: &Value| {
        let history = overview["history"].as_array().unwrap().iter();
        history
            .map(|run| run["restorable"].as_bool().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(restorable(&full), [true, false]);
    assert_eq!(full["snapshots"], 1);
    assert_eq!(full["source_bytes"], 5);
    assert_eq!(full["running"][0]["id"], running);
    assert_eq!(full["latest"].as_array().unwrap().len(), 1);
    assert_eq!(full["latest"][0]["id"], runs[1]);
    let history: Vec<_> = full["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["id"].clone())
        .collect();
    assert_eq!(history, runs);
    let measured = async {
        while overview().await["stored_bytes"].as_u64() <= Some(0) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), measured)
        .await
        .expect("the store is measured again after the backups");

    let statistics = |query: &'static str| {
        let (server, cookie) = (&server, &device.cookie);
        async move {
            let path = format!("/statistics?{query}");
            server.web("GET", &path, cookie, Value::Null).await
        }
    };
    let today = statistics("days=1&offset_minutes=0").await.body;
    let figures = &today.as_array().unwrap().last().unwrap();
    assert_eq!(figures["device_id"], device.id);
    // The one that runs does not count yet.
    assert_eq!(
        (
            &figures["succeeded"],
            &figures["warnings"],
            &figures["failed"]
        ),
        // It came with a warning.
        (&json!(0), &json!(1), &json!(1))
    );
    assert_eq!(figures["bytes_uploaded"], 10);
    // Nobody reads what was read to find that out, so it is not sent.
    assert!(figures.get("bytes_read").is_none());
    // A clock 14 hours ahead is in the next day after 10 o'clock, and never in an earlier one.
    let ahead = statistics("days=366&offset_minutes=99999").await.body;
    assert!(ahead[0]["day"].as_i64() >= figures["day"].as_i64());
    assert_eq!(statistics("days=x&offset_minutes=0").await.status, 400);

    let path = format!("/snapshots/{}", runs[0]);
    let delete = server.web("DELETE", &path, &device.cookie, Value::Null);
    assert_eq!(delete.await.status, 204);
    let after = overview().await;
    assert_eq!(after["snapshots"], 0);
    assert_eq!(restorable(&after), [false, false]);

    // The numbers are the device's. Whatever they are, the page still shows every device.
    for bytes in [i64::MAX as u64, i64::MAX as u64, u64::MAX] {
        let of = server.begin(&device, one).await.body["run_id"].clone();
        let mut body = finish("succeeded", 0);
        body["stats"]["bytes"] = bytes.into();
        let path = format!("/runs/{of}/finish");
        let sent = server.agent("POST", &path, &device.token, body).await;
        assert_eq!(sent.status, 204);
    }
    // Each one is cut to what SQLite and browsers keep exact.
    assert_eq!(overview().await["source_bytes"], 3_u64 << 53);
}

/// As the web interface shows them: what is a problem there is one here.
#[tokio::test]
async fn the_history_can_be_asked_for_trouble_alone_and_for_what_is_whole() {
    let server = Server::start("runs-by-result").await;
    let cookie = server.set_up().await;
    let store = &server.app.store;
    let (one, two) = (add_job(store, 1).await, add_job(store, 2).await);
    let pool = store.pool();
    // What a run ended as, and in which lists it is.
    let mut kinds = Vec::new();
    let stats = serde_json::to_string(&RunStats::default()).unwrap();
    for (state, skipped, snapshot, stopped_for, damaged, result) in [
        ("succeeded", 0, 1, None, false, "complete"),
        ("warnings", 0, 1, None, false, "complete"),
        ("warnings", 3, 1, None, false, "trouble"),
        ("succeeded", 0, 1, None, true, "trouble"),
        ("warnings", 0, 1, None, true, "trouble"),
        ("failed", 0, 0, None, false, "trouble"),
        // Made again after the pause.
        ("failed", 0, 0, Some("paused"), false, "neither"),
        ("cancelled", 0, 0, None, false, "neither"),
        // Deleted since.
        ("succeeded", 0, 0, None, false, "neither"),
        ("warnings", 3, 0, None, false, "neither"),
        ("running", 0, 0, None, false, "neither"),
    ] {
        for of in [one, two] {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO runs (device_id, job_id, kind, started_by, state, started_ms,
                   sign_ms, finished_ms, stats, has_snapshot, pages, stopped_for)
                 VALUES (?1, ?2, 'full', 'manual', ?3, 1, 1, iif(?3 = 'running', NULL, 2),
                   json_set(?7, '$.files_skipped', ?4), ?5, 1, ?6) RETURNING id",
            )
            .bind(of.device)
            .bind(of.job)
            .bind(state)
            .bind(skipped)
            .bind(snapshot)
            .bind(stopped_for)
            .bind(&stats)
            .fetch_one(&pool)
            .await
            .unwrap();
            if damaged {
                sqlx::query("INSERT INTO damaged_snapshots (run_id) VALUES (?)")
                    .bind(id)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            kinds.push((id, of.job, result));
        }
    }
    let ids = async |query: &str| -> Vec<i64> {
        let answer = server.get(&format!("/runs?{query}"), &cookie).await;
        assert_eq!(answer.status, 200, "{query}: {}", answer.text);
        let runs = answer.body.as_array().unwrap().clone();
        runs.iter().map(|run| run["id"].as_i64().unwrap()).collect()
    };
    for wanted in ["trouble", "complete"] {
        let of = |job: Option<i64>| -> Vec<i64> {
            let mut found: Vec<i64> = kinds
                .iter()
                .filter(|(_, of, result)| *result == wanted && job.is_none_or(|job| job == *of))
                .map(|(id, ..)| *id)
                .collect();
            found.reverse();
            found
        };
        let all = ids(&format!("result={wanted}")).await;
        assert_eq!(all, of(None), "{wanted}");
        let of_one = format!("result={wanted}&job_id={}", one.job);
        assert_eq!(ids(&of_one).await, of(Some(one.job)));
        let of_two = format!("device_id={}&result={wanted}", two.device);
        assert_eq!(ids(&of_two).await, of(Some(two.job)));
        // Pages are full, whatever lies between.
        let page = ids(&format!("result={wanted}&limit=2")).await;
        assert_eq!(page, all[..2]);
        let next = format!("result={wanted}&limit=2&before={}", page[1]);
        assert_eq!(ids(&next).await, all[2..4]);
    }
    for odd in ["result=other", "result=", "device_id=x", "job_id=x"] {
        let refused = server.get(&format!("/runs?{odd}"), &cookie).await;
        let answer = (refused.status, refused.code());
        assert_eq!(answer, (400, "bad_request"), "{odd}");
    }
    server.stop().await;
}
