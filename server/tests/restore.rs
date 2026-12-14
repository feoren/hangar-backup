//! Looking into a snapshot, downloads, and what a device may read for a restore.

use hangar_backup_protocol::ChunkId;
use serde_json::{json, Value};

mod common;
use common::*;

struct Device {
    token: String,
    id: i64,
}

struct Setup {
    server: Server,
    cookie: String,
    device: Device,
    snapshot: i64,
}

const CONTENTS: [(&str, &str); 3] = [("a.txt", "first"), ("sub/b.txt", "second"), ("z", "third")];

fn file(path: &str, content: &str) -> Value {
    let chunk = json!({ "id": ChunkId::of(content.as_bytes()), "len": content.len() });
    json!({
        "path": path, "modified_ns": 1, "mode": 420,
        "kind": { "type": "file", "size": content.len(), "chunks": [chunk] }
    })
}

fn restore(paths: Value, target: Value) -> Value {
    json!({ "device_id": null, "paths": paths, "target": target, "existing": "keep" })
}

fn original() -> Value {
    json!({ "type": "original" })
}

impl Setup {
    /// A device with one snapshot: `/home/me` with [`CONTENTS`].
    async fn new(test: &str) -> Self {
        let server = Server::start(test).await;
        let cookie = server.set_up().await;
        let device = enroll(&server, &cookie, "linux").await;
        let settings = json!({
            "name": "Documents", "enabled": true, "paths": ["/home/me"], "excludes": [],
            "schedules": [], "retention": { "keep_last": null, "keep_days": null }
        });
        let path = format!("/devices/{}/jobs", device.id);
        let job = server.web("POST", &path, &cookie, settings).await.body["id"].clone();
        let start = json!({ "job_id": job, "kind": "full", "trigger": "manual" });
        let run = server.agent("POST", "/runs", &device.token, start).await;
        let snapshot = run.body["run_id"].as_i64().unwrap();
        for (_, content) in CONTENTS {
            let headers = agent_headers(&device.token);
            let id = ChunkId::of(content.as_bytes());
            let path = format!("/agent/v1/chunks/{id}?run_id={snapshot}");
            assert_eq!(
                server.raw("PUT", &path, &headers, content).await.status,
                204
            );
        }
        let folder =
            |path: &str| json!({ "path": path, "modified_ns": 1, "kind": { "type": "directory" } });
        // Two pages, so chunks are asked for on either.
        let [a, b, z] = CONTENTS.map(|(name, content)| file(&format!("/home/me/{name}"), content));
        let pages = [
            json!([folder("/home/me"), a, folder("/home/me/sub")]),
            json!([b, z]),
        ];
        for (number, entries) in pages.into_iter().enumerate() {
            let page = json!({ "page": number, "entries": entries });
            let path = format!("/runs/{snapshot}/entries");
            assert_eq!(
                server
                    .agent("POST", &path, &device.token, page)
                    .await
                    .status,
                204
            );
        }
        let stats = json!({
            "files": 3, "folders": 2, "bytes": 16, "files_read": 3, "bytes_read": 16,
            "bytes_uploaded": 16, "files_skipped": 0
        });
        let finish = json!({
            "state": "succeeded", "pages": 2, "stats": stats, "warnings": [], "message": null
        });
        let path = format!("/runs/{snapshot}/finish");
        assert_eq!(
            server
                .agent("POST", &path, &device.token, finish)
                .await
                .status,
            204
        );
        Self {
            server,
            cookie,
            device,
            snapshot,
        }
    }

    async fn get(&self, path: &str) -> Answer {
        self.server
            .web("GET", path, &self.cookie, Value::Null)
            .await
    }

    async fn order(&self, request: Value) -> Answer {
        let path = format!("/snapshots/{}/restore", self.snapshot);
        self.server.web("POST", &path, &self.cookie, request).await
    }

    async fn ask(&self, device: &Device, path: &str) -> Answer {
        self.server
            .agent("GET", path, &device.token, Value::Null)
            .await
    }

    async fn chunk(&self, device: &Device, command: &Value, content: &str, page: u32) -> Answer {
        let id = ChunkId::of(content.as_bytes());
        let path = format!("/commands/{command}/chunks/{id}?page={page}");
        self.ask(device, &path).await
    }

    /// Cuts every chunk on the disk short.
    fn damage_chunks(&self, test: &str) {
        let chunks = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/access")
            .join(test)
            .join("data/chunks");
        for folder in std::fs::read_dir(chunks).unwrap() {
            for file in std::fs::read_dir(folder.unwrap().path()).unwrap() {
                std::fs::write(file.unwrap().path(), [1; 60]).unwrap();
            }
        }
    }
}

fn agent_headers(token: &str) -> String {
    format!("hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n")
}

async fn enroll(server: &Server, cookie: &str, platform: &str) -> Device {
    let mut body = enrollment(&server.invite(cookie).await.code);
    body["platform"] = platform.into();
    let answer = server.agent("POST", "/enroll", "", body).await;
    Device {
        token: answer.body["token"].as_str().unwrap().to_owned(),
        id: answer.body["device_id"].as_i64().unwrap(),
    }
}

fn paths(entries: &Value) -> Vec<&str> {
    let entries = entries.as_array().unwrap().iter();
    entries
        .map(|entry| entry["path"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_snapshot_shows_its_folders_and_hands_out_files() {
    let setup = Setup::new("browse").await;
    let base = format!("/snapshots/{}", setup.snapshot);
    let top = setup.get(&format!("{base}/entries")).await;
    assert_eq!(paths(&top.body["entries"]), ["/home/me"]);
    let inside = setup
        .get(&format!("{base}/entries?path=/home/me"))
        .await
        .body;
    assert_eq!(
        paths(&inside["entries"]),
        ["/home/me/a.txt", "/home/me/sub", "/home/me/z"]
    );
    assert_eq!(
        inside["entries"][0],
        json!({ "path": "/home/me/a.txt", "name": "a.txt", "type": "file", "size": 5, "modified_ns": 1 })
    );
    assert_eq!(inside["next"], Value::Null);
    for missing in [
        "/entries?path=/home",
        "/file?path=/nowhere",
        "/file?path=/home/me",
    ] {
        let answer = setup.get(&format!("{base}{missing}")).await;
        assert_eq!(
            (answer.status, answer.code()),
            (404, "not_found"),
            "{missing}"
        );
    }
    assert_eq!(setup.get("/snapshots/99/entries").await.status, 404);

    let path = format!("{base}/file?path=/home/me/sub/b.txt");
    let file = setup.get(&path).await;
    assert_eq!((file.status, file.text.as_str()), (200, "second"));
    for (name, value) in [
        ("content-length", "6"),
        ("content-disposition", "attachment; filename*=UTF-8''b.txt"),
        ("x-content-type-options", "nosniff"),
        ("cache-control", "no-store"),
        ("content-type", "application/octet-stream"),
    ] {
        assert_eq!(file.header(name), Some(value), "{name}");
    }
    let stranger = setup.server.web("GET", &path, "", Value::Null).await;
    assert_eq!(stranger.status, 401);

    setup.damage_chunks("browse");
    let damaged = setup.get(&path).await;
    assert_eq!((damaged.status, damaged.code()), (410, "damaged"));
}

#[tokio::test]
async fn an_order_opens_only_what_it_names_and_only_until_it_is_answered() {
    let setup = Setup::new("order-access").await;
    let (server, device) = (&setup.server, &setup.device);
    let order = setup
        .order(restore(json!(["/home/me/sub"]), original()))
        .await;
    assert_eq!((order.status, &order.body["result"]), (200, &Value::Null));
    let id = order.body["id"].clone();
    let poll = setup.ask(device, "/poll?revision=1&agent_version=1").await;
    assert_eq!(
        poll.body["commands"],
        json!([{
            "id": id, "action": "restore", "snapshot_id": setup.snapshot,
            "paths": ["/home/me/sub"], "target": { "type": "original" }, "existing": "keep",
            "platform": "linux", "same_device": true
        }])
    );
    // While the device works on it, it comes no more.
    let path = format!("/poll?revision=1&agent_version=1&working={id}");
    assert_eq!(setup.ask(device, &path).await.body["commands"], json!([]));

    let first = setup
        .ask(device, &format!("/commands/{id}/entries?page=0"))
        .await
        .body;
    assert_eq!(paths(&first["entries"]), ["/home/me", "/home/me/sub"]);
    assert_eq!(
        (&first["page"], &first["next_page"]),
        (&json!(0), &json!(1))
    );
    let second = setup
        .ask(device, &format!("/commands/{id}/entries?page=1"))
        .await
        .body;
    assert_eq!(paths(&second["entries"]), ["/home/me/sub/b.txt"]);
    let end = setup
        .ask(device, &format!("/commands/{id}/entries?page=2"))
        .await
        .body;
    assert_eq!(
        (&end["entries"], &end["next_page"]),
        (&json!([]), &Value::Null)
    );

    assert_eq!(setup.chunk(device, &id, "second", 1).await.text, "second");
    for (content, page) in [("first", 0), ("third", 1), ("second", 0), ("second", 7)] {
        let refused = setup.chunk(device, &id, content, page).await;
        assert_eq!(
            (refused.status, refused.code()),
            (403, "not_included"),
            "{content}"
        );
    }
    let other = enroll(server, &setup.cookie, "linux").await;
    assert_eq!(setup.chunk(&other, &id, "second", 1).await.code(), "over");
    let entries = format!("/commands/{id}/entries?page=0");
    assert_eq!(setup.ask(&other, &entries).await.code(), "over");

    // Nobody deletes a snapshot under a restore.
    let delete = || server.app.store.delete_snapshot(setup.snapshot);
    assert!(delete().await.is_err());
    let result = json!({
        "result": "restored", "files": 1, "bytes": 6, "kept": 0, "failed": 0, "warnings": []
    });
    let path = format!("/commands/{id}/result");
    let answer = server
        .agent("POST", &path, &other.token, result.clone())
        .await;
    assert_eq!(answer.status, 404);
    // The result of another kind of command is none to this one.
    for wrong in [
        json!({ "result": "done" }),
        json!({ "result": "browsed", "entries": [], "more": false }),
    ] {
        let answer = server.agent("POST", &path, &device.token, wrong).await;
        assert_eq!((answer.status, answer.code()), (422, "answer"));
    }
    let answer = server
        .agent("POST", &path, &device.token, result.clone())
        .await;
    assert_eq!(answer.status, 204);
    assert_eq!(
        setup.get(&format!("/commands/{id}")).await.body["result"],
        result
    );
    assert_eq!(setup.chunk(device, &id, "second", 1).await.code(), "over");
    assert_eq!(setup.ask(device, &entries).await.code(), "over");
    delete().await.unwrap();
    let listed = setup.get("/restores").await.body;
    let ids: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["id"])
        .collect();
    assert!(ids.contains(&&json!(id)), "found again without its address");
    assert_eq!(listed[0]["state"], "succeeded");
    assert_eq!(listed[0]["snapshot_id"], setup.snapshot);
}

#[tokio::test]
async fn a_withdrawn_order_ends_at_once_and_damage_is_named() {
    let setup = Setup::new("withdrawn").await;
    let order = setup.order(restore(json!([]), original())).await.body["id"].clone();
    let again = setup.order(restore(json!([]), original())).await.body["id"].clone();
    assert_eq!(order, again, "one order is enough");
    setup.damage_chunks("withdrawn");
    let damaged = setup.chunk(&setup.device, &order, "first", 0).await;
    assert_eq!((damaged.status, damaged.code()), (410, "damaged"));

    let path = format!("/commands/{order}/cancel");
    let cancel = || setup.server.web("POST", &path, &setup.cookie, Value::Null);
    assert_eq!(cancel().await.status, 204);
    assert_eq!(cancel().await.code(), "over");
    let unknown = setup
        .server
        .web("POST", "/commands/99/cancel", &setup.cookie, Value::Null);
    assert_eq!(unknown.await.status, 404);
    assert_eq!(
        setup.chunk(&setup.device, &order, "first", 0).await.code(),
        "over"
    );
    let status = setup.get(&format!("/commands/{order}")).await;
    assert_eq!(status.body["result"]["result"], "failed");
    let listed = setup.get("/restores").await.body;
    assert_eq!(listed[0]["state"], "failed");
}

#[tokio::test]
async fn orders_that_make_no_sense_are_refused() {
    let setup = Setup::new("refused").await;
    let folder = |path: &str| json!({ "type": "folder", "path": path });
    let windows = enroll(&setup.server, &setup.cookie, "windows").await;
    let to = |device: i64, target: Value| {
        let mut request = restore(json!([]), target);
        request["device_id"] = device.into();
        request
    };
    for (request, code) in [
        (restore(json!(["a/../b"]), original()), "paths"),
        (restore(json!(vec!["/a"; 1001]), original()), "paths"),
        (restore(json!([]), folder("C:/restored")), "target"),
        (restore(json!([]), folder("/a/../b")), "target"),
        (to(windows.id, original()), "platform"),
        (to(windows.id, folder("/restored")), "target"),
        (to(99, original()), "not_found"),
    ] {
        assert_eq!(setup.order(request).await.code(), code);
    }
    let elsewhere = setup.order(to(windows.id, folder("C:/restored"))).await;
    assert_eq!(elsewhere.status, 200);
    let poll = setup
        .ask(&windows, "/poll?revision=0&agent_version=1")
        .await;
    assert_eq!(poll.body["commands"][0]["same_device"], false);
    // Nobody deletes the backup under it, neither with its job nor with its device.
    let job = setup.get("/jobs").await.body[0]["id"].clone();
    let source = format!("/devices/{}", setup.device.id);
    for path in [format!("/jobs/{job}"), source.clone()] {
        let delete = setup
            .server
            .web("DELETE", &path, &setup.cookie, Value::Null);
        let delete = delete.await;
        assert_eq!((delete.status, delete.code()), (409, "restoring"), "{path}");
    }
    for n in 0..50 {
        let request = restore(json!([]), folder(&format!("/{n}")));
        assert_eq!(setup.order(request).await.status, 200);
    }
    let one_more = setup.order(restore(json!([]), folder("/more"))).await;
    assert_eq!(one_more.code(), "too_many_restores");
    let withdraw = format!("/commands/{}/cancel", elsewhere.body["id"]);
    let web = |method, path| setup.server.web(method, path, &setup.cookie, Value::Null);
    assert_eq!(web("POST", &withdraw).await.status, 204);
    // Its own open restores do not keep a device.
    assert_eq!(web("DELETE", &source).await.status, 204);
}

/// A restore can take days. Only silence ends it.
#[tokio::test]
async fn an_order_the_device_works_on_is_not_withdrawn() {
    let setup = Setup::new("long").await;
    let id = setup.order(restore(json!([]), original())).await.body["id"].clone();
    let command = id.as_i64().unwrap();
    let hour = 60 * 60 * 1000;
    let commands = &setup.server.app.commands;
    let now = 1_000 * 24 * hour * 25;
    let open = async || commands.status(command).await.unwrap().result.is_none();
    commands
        .sign(setup.device.id, &[command], now)
        .await
        .unwrap();
    commands.tidy(now + 23 * hour).await.unwrap();
    assert!(open().await);
    commands.tidy(now + 25 * hour).await.unwrap();
    assert!(!open().await);
    // The answer stays for a week from then on, however old the order is.
    commands.tidy(now + 6 * 24 * hour).await.unwrap();
    assert!(commands.status(command).await.is_ok());
    commands.tidy(now + 9 * 24 * hour).await.unwrap();
    assert!(commands.status(command).await.is_err());
}

#[tokio::test]
async fn the_database_names_no_file_of_an_order_or_its_result() {
    let setup = Setup::new("secret-orders").await;
    let folder = json!({ "type": "folder", "path": "/secret-target" });
    let order = setup
        .order(restore(json!(["/home/me/secret-file"]), folder))
        .await;
    let path = format!("/commands/{}/result", order.body["id"]);
    let warning = json!({ "path": "/home/me/secret-file", "message": "x" });
    let result = json!({
        "result": "restored", "files": 0, "bytes": 0, "kept": 0, "failed": 1,
        "warnings": [warning]
    });
    let answer = setup
        .server
        .agent("POST", &path, &setup.device.token, result);
    assert_eq!(answer.await.status, 204);
    setup.server.stop().await;
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/.tmp/access/secret-orders/data");
    let database = std::fs::read(data.join("hangar-backup.db")).unwrap();
    assert!(!database.windows(6).any(|part| part == b"secret"));
}

#[tokio::test]
async fn the_admin_deletes_a_snapshot_unless_it_is_being_restored() {
    let setup = Setup::new("delete").await;
    let path = format!("/snapshots/{}", setup.snapshot);
    let delete = || {
        setup
            .server
            .web("DELETE", &path, &setup.cookie, Value::Null)
    };
    let order = setup.order(restore(json!([]), original())).await.body["id"].clone();
    assert_eq!(delete().await.code(), "restoring");
    let cancel = format!("/commands/{order}/cancel");
    let cancelled = setup
        .server
        .web("POST", &cancel, &setup.cookie, Value::Null);
    assert_eq!(cancelled.await.status, 204);
    assert_eq!(delete().await.status, 204);
    assert_eq!(delete().await.status, 404);
    assert_eq!(setup.get(&format!("{path}/entries")).await.status, 404);
    let run = setup.get(&format!("/runs/{}", setup.snapshot)).await;
    assert_eq!(run.body["restorable"], false, "the history stays");
}
