//! Why something went wrong, as a code the web interface has a sentence for, and what else a run and
//! a restore say about themselves.

use std::time::Duration;

use hangar_backup_protocol::{Reason, RunState, Warning};
use hangar_backup_server::store::NewRun;
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::{enrollment, folder_of, Server};

struct Setup {
    server: Server,
    cookie: String,
    token: String,
    device: i64,
    job: i64,
}

impl Setup {
    async fn new(test: &str) -> Self {
        let server = Server::start(test).await;
        let cookie = server.set_up().await;
        let invite = server.invite(&cookie).await;
        let enrolled = server.agent("POST", "/enroll", "", enrollment(&invite.code));
        let enrolled = enrolled.await.body;
        let device = enrolled["device_id"].as_i64().unwrap();
        let settings = json!({
            "name": "Files", "enabled": true, "method": "incremental", "paths": ["/"],
            "excludes": [], "schedules": [],
            "retention": { "keep_last": null, "keep_days": null }
        });
        let path = format!("/devices/{device}/jobs");
        let made = server.web("POST", &path, &cookie, settings).await;
        Self {
            token: enrolled["token"].as_str().unwrap().to_owned(),
            job: made.body["id"].as_i64().unwrap(),
            server,
            cookie,
            device,
        }
    }

    async fn restart(self, test: &str) -> Self {
        self.server.stop().await;
        let hold = Duration::from_millis(50);
        Self {
            server: Server::start_in(&folder_of(test), true, hold).await,
            ..self
        }
    }

    async fn agent(&self, path: &str, body: Value) -> Value {
        let answer = self.server.agent("POST", path, &self.token, body).await;
        assert!(answer.status < 300, "{path}: {}", answer.text);
        answer.body
    }

    async fn get(&self, path: &str) -> Value {
        let answer = self.server.web("GET", path, &self.cookie, Value::Null);
        let answer = answer.await;
        assert_eq!(answer.status, 200, "{path}: {}", answer.text);
        answer.body
    }

    async fn begin(&self, trigger: &str) -> i64 {
        let run = json!({ "job_id": self.job, "kind": "full", "trigger": trigger, "after": null });
        self.agent("/runs", run).await["run_id"].as_i64().unwrap()
    }

    async fn finish(&self, run: i64, mut end: Value) {
        end["pages"] = 0.into();
        end["stats"] = serde_json::to_value(hangar_backup_protocol::RunStats::default()).unwrap();
        self.agent(&format!("/runs/{run}/finish"), end).await;
    }

    /// Straight into the store: a backup with one file.
    async fn backed_up(&self) -> i64 {
        let new = NewRun {
            device: self.device,
            job: self.job,
            kind: hangar_backup_protocol::BackupKind::Full,
            trigger: hangar_backup_protocol::Trigger::Manual,
        };
        back_up(&self.server.app.store, new, &[b"content"]).await
    }
}

#[tokio::test]
async fn a_run_says_why_also_after_a_restart() {
    let test = "reason-run";
    let setup = Setup::new(test).await;
    let config = setup
        .server
        .agent(
            "GET",
            "/poll?revision=-1&agent_version=1&features=",
            &setup.token,
            Value::Null,
        )
        .await;
    assert_eq!(config.body["config"]["takes_reasons"], true);
    let run = setup.begin("manual").await;
    let reason = json!({ "code": "file_unreadable", "detail": "access denied" });
    setup
        .finish(
            run,
            json!({
                "state": "failed", "message": "It did not work.",
                "reason": { "code": "hook_before_exit", "detail": "3" },
                "warnings": [
                    { "path": "/a", "message": "no", "reason": reason },
                    { "path": "/b", "message": "no", "reason": { "code": "Not a code!", "detail": null } },
                    { "path": "/c", "message": "an older agent" },
                ]
            }),
        )
        .await;
    let check = |details: Value| {
        assert_eq!(details["message"], "It did not work.");
        assert_eq!(
            details["reason"],
            json!({ "code": "hook_before_exit", "detail": "3" })
        );
        let warnings = details["warnings"].as_array().unwrap();
        assert_eq!(warnings[0]["reason"], reason);
        for warning in &warnings[1..] {
            assert!(
                warning.get("reason").is_none_or(Value::is_null),
                "{warning}"
            );
            assert!(warning["message"].is_string(), "the sentence stays");
        }
    };
    check(setup.get(&format!("/runs/{run}")).await);
    let setup = setup.restart(test).await;
    check(setup.get(&format!("/runs/{run}")).await);
    setup.server.stop().await;
}

#[tokio::test]
async fn what_the_server_ends_has_a_reason_too() {
    let test = "reason-server";
    let setup = Setup::new(test).await;
    let code = |details: &Value| details["reason"]["code"].clone();
    // The agent began anew, so it had stopped in the middle.
    let first = setup.begin("manual").await;
    let second = setup.begin("manual").await;
    let details = setup.get(&format!("/runs/{first}")).await;
    assert_eq!(
        (&details["state"], code(&details)),
        (&json!("failed"), json!("agent_stopped"))
    );
    assert!(details["message"].is_string());
    // The server itself.
    let setup = setup.restart(test).await;
    let details = setup.get(&format!("/runs/{second}")).await;
    assert_eq!(
        (&details["state"], code(&details)),
        (&json!("failed"), json!("server_stopped"))
    );
    // Nothing was heard of it.
    let third = setup.begin("manual").await;
    setup.server.app.store.fail_runs(i64::MAX).await.unwrap();
    let details = setup.get(&format!("/runs/{third}")).await;
    assert_eq!(
        (&details["state"], code(&details)),
        (&json!("failed"), json!("silent"))
    );
    setup.server.stop().await;
}

#[tokio::test]
async fn a_failed_order_says_why_and_a_restore_whose_it_was() {
    let setup = Setup::new("reason-command").await;
    let snapshot = setup.backed_up().await;
    let path = format!("/snapshots/{snapshot}/restore");
    for (sent, kept) in [
        (
            json!({ "code": "agent_failed", "detail": "x" }),
            json!({ "code": "agent_failed", "detail": "x" }),
        ),
        (json!({ "code": "", "detail": null }), Value::Null),
    ] {
        let order = json!({
            "paths": ["/home/me"], "target": { "type": "original" }, "existing": "overwrite"
        });
        let ordered = setup.server.web("POST", &path, &setup.cookie, order).await;
        assert_eq!(ordered.status, 200, "{}", ordered.text);
        let id = &ordered.body["id"];
        let failed = json!({ "result": "failed", "message": "No.", "reason": sent });
        setup.agent(&format!("/commands/{id}/result"), failed).await;
        let status = setup.get(&format!("/commands/{id}")).await;
        assert_eq!(status["result"]["message"], "No.");
        assert_eq!(
            status["result"].get("reason").cloned().unwrap_or_default(),
            kept
        );
        let restore = setup.get(&format!("/restores/{id}")).await;
        let shown = restore
            .get("device_id")
            .or(restore["restore"].get("device_id"));
        assert_eq!(shown, Some(&json!(setup.device)), "{restore}");
    }
    let restores = setup.get("/restores").await;
    let restores = restores
        .as_array()
        .or(restores["restores"].as_array())
        .unwrap();
    assert!(restores
        .iter()
        .all(|restore| restore["device_id"] == setup.device));
    setup.server.stop().await;
}

#[tokio::test]
async fn a_run_says_that_its_backup_is_damaged() {
    let setup = Setup::new("reason-damaged").await;
    let (bad, good) = (setup.backed_up().await, setup.backed_up().await);
    sqlx::query("INSERT INTO damaged_snapshots (run_id) VALUES (?)")
        .bind(bad)
        .execute(&setup.server.app.store.pool())
        .await
        .unwrap();
    let runs = setup.get("/runs").await;
    let damaged = |id: i64| {
        let runs = runs.as_array().unwrap().iter();
        runs.clone().find(|run| run["id"] == id).unwrap()["damaged"].clone()
    };
    assert_eq!(damaged(bad), true);
    assert_ne!(damaged(good), true);
    assert_eq!(setup.get(&format!("/runs/{bad}")).await["damaged"], true);
    setup.server.stop().await;
}

/// The program after it failed, or a file changed while it was read.
#[tokio::test]
async fn a_backup_with_every_file_counts_as_a_good_one() {
    let setup = Setup::new("reason-whole").await;
    let mut runs = Vec::new();
    for skipped in [0, 0, 3, u64::MAX] {
        let store = &setup.server.app.store;
        let new = NewRun {
            device: setup.device,
            job: setup.job,
            kind: hangar_backup_protocol::BackupKind::Full,
            trigger: hangar_backup_protocol::Trigger::Manual,
        };
        let run = start(store, new).await;
        store.put_page(run, 0, home()).await.unwrap();
        let mut end = end(RunState::Warnings, 1);
        end.stats.files_skipped = skipped;
        store.finish_run(run, end).await.unwrap();
        runs.push(run.run);
    }
    sqlx::query("INSERT INTO damaged_snapshots (run_id) VALUES (?)")
        .bind(runs[1])
        .execute(&setup.server.app.store.pool())
        .await
        .unwrap();
    let days = setup.get("/statistics?days=2&offset_minutes=0").await;
    let sum = |state: &str| -> u64 {
        let days = days.as_array().unwrap().iter();
        days.map(|day| day[state].as_u64().unwrap()).sum()
    };
    assert_eq!(
        (sum("succeeded"), sum("warnings"), sum("failed")),
        (2, 2, 0)
    );
    let overview = setup.get("/overview").await;
    let history: Vec<_> = overview["history"].as_array().unwrap().iter().collect();
    let skipped: Vec<_> = history
        .iter()
        .map(|run| run["files_skipped"].as_u64())
        .collect();
    assert_eq!(skipped, [Some(0), Some(0), Some(3), Some(1 << 53)]);
    let damaged: Vec<_> = history.iter().map(|run| run["damaged"] == true).collect();
    assert_eq!(damaged, [false, true, false, false]);
    // No `stop`: the overview has the store measured, which goes on for a moment.
    assert!(history.iter().all(|run| run["state"] == "warnings"));
}

/// The server counts the gaps from what the device warns of, so one that says it left out nothing
/// has no whole backup.
#[tokio::test]
async fn what_the_warnings_miss_is_counted() {
    let setup = Setup::new("reason-count").await;
    let store = &setup.server.app.store;
    let new = NewRun {
        device: setup.device,
        job: setup.job,
        kind: hangar_backup_protocol::BackupKind::Full,
        trigger: hangar_backup_protocol::Trigger::Manual,
    };
    let whole = [
        Some("file_changed"),
        Some("hook_after_exit"),
        Some("hook_after_failed"),
        Some("hook_after_owed"),
        Some("hooks_unusable"),
        None,
        Some("No code"),
    ];
    let gaps = [
        "file_in_use",
        "file_gone",
        "folder_changed",
        "path_excluded",
        "path_missing",
        "path_is_link",
        "path_empty",
        "name_reserved",
        "of_a_newer_agent",
    ];
    let mut cases: Vec<(Vec<Option<&str>>, u64, u64)> = vec![(whole.to_vec(), 0, 0)];
    cases.extend(gaps.map(|code| (vec![Some(code), Some("file_changed"), None], 0, 1)));
    cases.push((vec![Some("file_gone"), Some("file_in_use")], 1, 2));
    // More than the list holds, as the device counted.
    cases.push((vec![Some("file_gone")], 7, 7));
    for (codes, said, counted) in cases {
        let run = start(store, new).await;
        store.put_page(run, 0, home()).await.unwrap();
        let mut end = end(RunState::Succeeded, 1);
        end.stats.files_skipped = said;
        end.warnings = codes
            .iter()
            .map(|code| Warning {
                path: "/home/me/x".into(),
                message: "x".into(),
                reason: code.map(|code| Reason {
                    code: code.into(),
                    detail: None,
                }),
            })
            .collect();
        store.finish_run(run, end).await.unwrap();
        let shown = setup.get(&format!("/runs/{}", run.run)).await;
        assert_eq!(shown["stats"]["files_skipped"], counted, "{codes:?}");
        assert_eq!(shown["state"], "warnings", "{codes:?}");
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn a_run_because_of_a_drive_is_shown_as_one() {
    let setup = Setup::new("reason-connected").await;
    let run = setup.begin("connected").await;
    setup
        .finish(
            run,
            json!({ "state": "failed", "message": null, "warnings": [] }),
        )
        .await;
    let other = setup.begin("schedule").await;
    assert_eq!(
        setup.get(&format!("/runs/{run}")).await["trigger"],
        "connected"
    );
    assert_eq!(
        setup.get(&format!("/runs/{other}")).await["trigger"],
        "schedule"
    );
    let state = setup.get(&format!("/runs/{run}")).await["state"].clone();
    assert_eq!(state, serde_json::to_value(RunState::Failed).unwrap());
    setup.server.stop().await;
}
