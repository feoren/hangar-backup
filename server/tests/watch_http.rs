//! The routes that watch over the backups (ADR 0006), as the web interface and an agent use them.

use std::time::Duration;

use serde_json::{json, Value};

mod common;
use common::*;

struct Device {
    id: i64,
    token: String,
    cookie: String,
}

async fn device(server: &Server) -> Device {
    let cookie = server.set_up().await;
    let invite = server.invite(&cookie).await;
    let enrolled = server.agent("POST", "/enroll", "", enrollment(&invite.code));
    let enrolled = enrolled.await.body;
    Device {
        id: enrolled["device_id"].as_i64().unwrap(),
        token: enrolled["token"].as_str().unwrap().to_owned(),
        cookie,
    }
}

async fn poll(server: &Server, device: &Device, revision: i64, features: &str) -> Value {
    let path = format!("/poll?revision={revision}&agent_version=1&features={features}");
    let answer = server.agent("GET", &path, &device.token, Value::Null).await;
    assert_eq!(answer.status, 200);
    answer.body
}

fn job(hooks: Value) -> Value {
    json!({
        "name": "Files", "enabled": true, "method": "incremental", "paths": ["/home/me"],
        "excludes": [], "schedules": [], "retention": { "keep_last": null, "keep_days": null },
        "hooks": hooks
    })
}

#[tokio::test]
async fn limits_reach_an_agent_that_knows_them() {
    let server = Server::start("watch-limits").await;
    let device = device(&server).await;
    let path = format!("/devices/{}/limits", device.id);
    let limits = json!({
        "upload_kib_per_second": 512, "wait_on_battery": true, "wait_on_metered": false
    });
    let set = |limits: &Value| server.web("PUT", &path, &device.cookie, limits.clone());
    assert_eq!(set(&limits).await.code(), "unsupported");
    let before = poll(&server, &device, -1, "limits").await["config"]["revision"].clone();
    let mut wrong = limits.clone();
    wrong["upload_kib_per_second"] = 63.into();
    let refused = set(&wrong).await;
    assert_eq!((refused.status, refused.code()), (422, "limits"));
    assert_eq!(set(&limits).await.status, 204);
    let config = poll(&server, &device, before.as_i64().unwrap(), "limits").await;
    assert_eq!(config["config"]["limits"], limits);
    // An older version came back, and then the new one again: it may have lost them meanwhile.
    let revision = config["config"]["revision"].as_i64().unwrap();
    let older = poll(&server, &device, revision, "").await["config"].clone();
    let revision = older["revision"].as_i64().unwrap();
    let again = poll(&server, &device, revision, "keep_both,image,hooks,limits").await;
    assert_eq!(again["config"]["limits"], limits);
    let revision = again["config"]["revision"].as_i64().unwrap();
    let same = poll(&server, &device, revision, "keep_both,image,hooks,limits").await;
    assert_eq!(same["config"], Value::Null, "nothing new");
    poll(&server, &device, revision, "limits").await;
    let list = server.web("GET", "/devices", &device.cookie, Value::Null);
    let shown = list.await.body[0].clone();
    assert_eq!(shown["limits"], limits);
    assert_eq!(
        (&shown["can_limit"], &shown["can_hooks"]),
        (&json!(true), &json!(false))
    );
    let nobody = server.web("PUT", "/devices/99/limits", &device.cookie, limits);
    assert_eq!(nobody.await.status, 404);
}

#[tokio::test]
async fn a_job_with_hooks_is_only_for_an_agent_that_knows_them() {
    let server = Server::start("watch-hooks").await;
    let device = device(&server).await;
    let path = format!("/devices/{}/jobs", device.id);
    let hooks = json!({ "before": "dump.sh", "after": null });
    let create = |hooks: Value| server.web("POST", &path, &device.cookie, job(hooks));
    assert_eq!(create(hooks.clone()).await.code(), "unsupported");
    let plain = create(Value::Null).await;
    assert_eq!(plain.status, 200);
    let id = plain.body["id"].clone();
    let path = format!("/jobs/{id}");
    let change = |hooks: Value| server.web("PUT", &path, &device.cookie, job(hooks));
    assert_eq!(change(hooks.clone()).await.code(), "unsupported");

    poll(&server, &device, -1, "hooks").await;
    assert_eq!(
        change(json!({ "before": "../x", "after": null }))
            .await
            .code(),
        "job"
    );
    assert_eq!(change(hooks.clone()).await.status, 204);
    let config = poll(&server, &device, -1, "hooks").await["config"].clone();
    assert_eq!(config["jobs"][0]["hooks"], hooks);
    // An older version came back, and then the new one again.
    let config = poll(&server, &device, -1, "").await["config"].clone();
    assert_eq!(config["jobs"], json!([]));
    let revision = config["revision"].as_i64().unwrap();
    let config = poll(&server, &device, revision, "hooks").await["config"].clone();
    assert_eq!(config["jobs"][0]["id"], id);
}

#[tokio::test]
async fn the_device_names_the_programs_in_its_hook_folder() {
    let server = Server::start_changed("watch-hook-list", |app| {
        app.browse_wait = Duration::from_millis(500);
    })
    .await;
    let device = device(&server).await;
    let path = format!("/devices/{}/hooks", device.id);
    let ask = || server.web("POST", &path, &device.cookie, json!({}));
    let refused = ask().await;
    assert_eq!((refused.status, refused.code()), (409, "unsupported"));
    poll(&server, &device, -1, "hooks").await;
    let silent = ask().await;
    assert_eq!((silent.status, silent.code()), (504, "silent"));

    let entry = |path: &str, name: &str, is_folder: bool| json!({ "path": path, "name": name, "is_folder": is_folder, "size": null });
    let entries = json!([
        entry("/etc/hangar-backup-agent/hooks", "hooks", true),
        entry("/etc/hangar-backup-agent/hooks/dump.sh", "dump.sh", false),
        entry("/etc/hangar-backup-agent/hooks/sub", "sub", true),
        entry("/etc/hangar-backup-agent/hooks/a b", "a b", false),
        entry("/etc/hangar-backup-agent/hooks/x", "../x", false),
    ]);
    let answer = async {
        for _ in 0..100 {
            let commands = poll(&server, &device, 0, "hooks").await["commands"].clone();
            let Some(command) = commands.get(0) else {
                continue;
            };
            assert_eq!(command["action"], "list_hooks");
            let path = format!("/commands/{}/result", command["id"]);
            let result = json!({ "result": "browsed", "entries": entries, "more": false });
            let sent = server.agent("POST", &path, &device.token, result).await;
            assert_eq!(sent.status, 204);
            return;
        }
        panic!("no command came");
    };
    let (list, ()) = tokio::join!(ask(), answer);
    let expected = json!({ "folder": "/etc/hangar-backup-agent/hooks", "names": ["dump.sh"] });
    assert_eq!(list.body, expected);
}

#[tokio::test]
async fn the_size_of_the_store_is_noted_without_anybody_asking() {
    let server = Server::start_changed("watch-storage", |app| {
        app.housekeeping = Duration::from_millis(20);
    })
    .await;
    let device = device(&server).await;
    let path = format!("/devices/{}/jobs", device.id);
    let created = server.web("POST", &path, &device.cookie, job(Value::Null));
    let id = created.await.body["id"].clone();
    let path = "/statistics/storage?days=7&offset_minutes=0";
    for _ in 0..200 {
        let answer = server.web("GET", path, &device.cookie, Value::Null).await;
        assert_eq!(answer.status, 200);
        let none = json!([{
            "job_id": id, "device_id": device.id, "snapshots": 0, "latest_bytes": 0,
            "bytes_uploaded": 0
        }]);
        assert_eq!(answer.body["jobs"], none);
        if let Some(day) = answer.body["days"].get(0) {
            assert_eq!(day["stored_bytes"], 0);
            assert!(day["free_bytes"].as_u64().unwrap() > 0);
            server.stop().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("nothing was noted");
}

#[tokio::test]
async fn unknown_backups_and_bad_labels_are_refused() {
    let server = Server::start("watch-keep").await;
    let cookie = server.set_up().await;
    let keep = |label: &str| {
        let body = json!({ "label": label });
        server.web("PUT", "/snapshots/1/keep", &cookie, body)
    };
    assert_eq!(keep("tax").await.status, 404);
    assert_eq!(keep("").await.code(), "label");
    let release = server.web("DELETE", "/snapshots/1/keep", &cookie, Value::Null);
    assert_eq!(release.await.status, 404);
    let dismiss = server.web("POST", "/alarms/1/dismiss", &cookie, Value::Null);
    assert_eq!(dismiss.await.status, 404);
    let ids = json!({ "ids": [1, 2] });
    let several = server.web("POST", "/snapshots/delete", &cookie, ids).await;
    assert_eq!(several.body, json!({ "deleted": [1, 2], "refused": [] }));
    let overview = server.web("GET", "/overview", &cookie, Value::Null).await;
    assert_eq!(overview.body["alarms"], json!([]));
    let signed_out = server.web("POST", "/snapshots/delete", "", json!({ "ids": [1] }));
    assert_eq!(signed_out.await.status, 401);
}
