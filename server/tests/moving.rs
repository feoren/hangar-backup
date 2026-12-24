//! Moving to a new computer: its jobs are copies with paths that fit there, and they begin when the
//! files are back.

use std::sync::atomic::{AtomicU64, Ordering};

use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::{BackupKind, Entry, RunState, Trigger, Warning};
use hangar_backup_server::store::NewRun;
use serde_json::{json, Value};

mod common;
use common::backups::{folder as folder_at, *};
use common::{enrollment, folder_of, Answer, Server};

struct Device {
    id: i64,
    token: String,
}

struct Setup {
    server: Server,
    cookie: String,
    old: Device,
    new: Device,
}

/// Another one each time, as a browser draws it for each move.
fn request_id() -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    format!("a-move-{:016}", LAST.fetch_add(1, Ordering::Relaxed))
}

async fn enroll(server: &Server, cookie: &str, platform: &str) -> Device {
    let mut body = enrollment(&server.invite(cookie).await.code);
    body["platform"] = platform.into();
    let answer = server.agent("POST", "/enroll", "", body).await;
    Device {
        id: answer.body["device_id"].as_i64().unwrap(),
        token: answer.body["token"].as_str().unwrap().to_owned(),
    }
}

impl Setup {
    async fn new(test: &str) -> Self {
        Self::on(test, "linux").await
    }

    async fn on(test: &str, platform: &str) -> Self {
        let server = Server::start(test).await;
        let cookie = server.set_up().await;
        let old = enroll(&server, &cookie, platform).await;
        let new = enroll(&server, &cookie, platform).await;
        Self {
            server,
            cookie,
            old,
            new,
        }
    }

    async fn web(&self, method: &str, path: &str, body: Value) -> Answer {
        self.server.web(method, path, &self.cookie, body).await
    }

    async fn job(&self, paths: Value, enabled: bool) -> i64 {
        let settings = json!({
            "name": "Documents", "enabled": enabled, "paths": paths,
            "excludes": ["/home/me/*.tmp", "node_modules"],
            "schedules": [{ "kind": "full", "weekdays": [1], "minute": 60 }],
            "retention": { "keep_last": 3, "keep_days": null }
        });
        let path = format!("/devices/{}/jobs", self.old.id);
        let made = self.web("POST", &path, settings).await;
        made.body["id"].as_i64().expect(&made.text)
    }

    async fn backed_up(&self, job: i64) -> i64 {
        let entries = vec![folder_at("/home/me"), file("/home/me/a.txt", &[b"content"])];
        self.backed_up_with(job, entries).await
    }

    async fn backed_up_with(&self, job: i64, entries: Vec<Entry>) -> i64 {
        let run = NewRun {
            device: self.old.id,
            job,
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
        };
        let store = &self.server.app.store;
        let run = start(store, run).await;
        put(store, run, b"content").await.unwrap();
        store.put_page(run, 0, entries).await.unwrap();
        store
            .finish_run(run, end(RunState::Succeeded, 1))
            .await
            .unwrap();
        run.run
    }

    async fn moves(&self, jobs: &[i64], folder: Value, restore: bool) -> Answer {
        let body = json!({
            "to_device": self.new.id, "jobs": jobs, "folder": folder, "restore": restore,
            "request_id": request_id()
        });
        let path = format!("/devices/{}/move", self.old.id);
        self.web("POST", &path, body).await
    }

    /// What a poll of the new device with these features brings.
    async fn poll(&self, features: &str) -> Vec<Value> {
        let path = format!("/poll?revision=0&agent_version=1&features={features}");
        let poll = self
            .server
            .agent("GET", &path, &self.new.token, Value::Null)
            .await;
        poll.body["commands"].as_array().unwrap().clone()
    }

    /// The jobs of the new device.
    async fn there(&self) -> Vec<Value> {
        let jobs = self.web("GET", "/jobs", Value::Null).await.body;
        let jobs = jobs.as_array().unwrap().iter();
        jobs.filter(|job| job["device_id"] == self.new.id)
            .cloned()
            .collect()
    }

    async fn result(&self, command: &Value, failed: u64) {
        let warnings = if failed == 0 {
            json!([])
        } else {
            json!([{ "path": "/home/me/a.txt", "message": "no room" }])
        };
        let result = json!({
            "result": "restored", "files": 1, "bytes": 7, "kept": 0, "failed": failed,
            "warnings": warnings
        });
        let path = format!("/commands/{command}/result");
        let answer = self
            .server
            .agent("POST", &path, &self.new.token, result)
            .await;
        assert_eq!(answer.status, 204, "{}", answer.text);
    }
}

#[tokio::test]
async fn copied_jobs_get_the_paths_of_the_new_computer() {
    let setup = Setup::new("move-paths").await;
    let first = setup
        .job(json!(["/home/me", "/home/mean", "/data"]), true)
        .await;
    let second = setup.job(json!(["/srv"]), false).await;
    setup.backed_up(first).await;
    let folder = json!({ "from": "/home/me", "to": "/home/you" });
    let moved = setup.moves(&[second, first], folder, false).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    assert_eq!(moved.body["restores"], json!([]));
    let there = setup.there().await;
    let by = |id: &Value| there.iter().find(|job| job["id"] == *id).unwrap();
    let (off, on) = (by(&moved.body["jobs"][0]), by(&moved.body["jobs"][1]));
    assert_eq!(on["paths"], json!(["/home/you", "/home/mean", "/data"]));
    assert_eq!(on["excludes"], json!(["/home/you/*.tmp", "node_modules"]));
    assert_eq!(
        (&on["enabled"], &on["retention"]["keep_last"]),
        (&json!(true), &json!(3))
    );
    assert_eq!(
        (&off["enabled"], &off["paths"]),
        (&json!(false), &json!(["/srv"]))
    );
    assert!(on.get("held").is_none() && off.get("held").is_none());
    // The old ones are as they were.
    let jobs = setup.web("GET", "/jobs", Value::Null).await.body;
    let old = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["id"] == first);
    assert_eq!(old.unwrap()["paths"][0], "/home/me");
    setup.server.stop().await;
}

#[tokio::test]
async fn jobs_begin_when_their_files_are_back_also_after_a_restart() {
    let test = "move-restore";
    let mut setup = Setup::new(test).await;
    let job = setup.job(json!(["/home/me"]), true).await;
    let off = setup.job(json!(["/home/me"]), false).await;
    let empty = setup.job(json!(["/srv"]), true).await;
    let old = setup.backed_up(job).await;
    let snapshot = setup.backed_up(job).await;
    setup.backed_up(off).await;
    let moved = setup.moves(&[job, off, empty], Value::Null, true).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    let restores = moved.body["restores"].as_array().unwrap().clone();
    assert_eq!(restores.len(), 2, "there is no backup of the third");
    let state = |jobs: &[Value]| -> Vec<(bool, Value)> {
        let mut jobs = jobs.to_vec();
        jobs.sort_by_key(|job| job["id"].as_i64());
        jobs.iter()
            .map(|job| {
                let held = job.get("held").cloned().unwrap_or_default();
                (job["enabled"].as_bool().unwrap(), held)
            })
            .collect()
    };
    let there = setup.there().await;
    let waiting = [
        (false, json!("restoring")),
        (false, Value::Null),
        (true, Value::Null),
    ];
    assert_eq!(state(&there), waiting);

    let path = "/poll?revision=0&agent_version=1";
    let poll = setup
        .server
        .agent("GET", path, &setup.new.token, Value::Null)
        .await;
    let command = &poll.body["commands"][0];
    assert_eq!(command["action"], "restore");
    assert_eq!(command["snapshot_id"], snapshot);
    assert_ne!(command["snapshot_id"], old);
    assert_eq!(command["existing"], "keep");
    assert_eq!(command["target"]["type"], "original");
    let held = setup
        .web("DELETE", &format!("/snapshots/{snapshot}"), Value::Null)
        .await;
    assert_eq!(held.code(), "restoring");

    setup.server.stop().await;
    let hold = std::time::Duration::from_millis(50);
    setup.server = Server::start_in(&folder_of(test), true, hold).await;
    assert_eq!(state(&setup.there().await), waiting);
    setup.result(&restores[0], 0).await;
    setup.result(&restores[1], 0).await;
    let jobs = setup.there().await;
    let begun = [
        (true, Value::Null),
        (false, Value::Null),
        (true, Value::Null),
    ];
    assert_eq!(state(&jobs), begun);
    // The agent hears of it.
    let poll = setup
        .server
        .agent("GET", path, &setup.new.token, Value::Null)
        .await;
    let config = poll.body["config"]["jobs"].as_array().unwrap();
    assert_eq!(
        config.iter().filter(|job| job["enabled"] == true).count(),
        2
    );
    setup.server.stop().await;
}

#[tokio::test]
async fn a_restore_that_failed_leaves_the_job_off_until_the_admin_decides() {
    let setup = Setup::new("move-failed").await;
    let job = setup.job(json!(["/home/me"]), true).await;
    setup.backed_up(job).await;
    for how in ["incomplete", "failed", "cancelled", "withdrawn"] {
        let moved = setup.moves(&[job], Value::Null, true).await;
        let (made, command) = (&moved.body["jobs"][0], &moved.body["restores"][0]);
        let id = command.as_i64().expect(&moved.text);
        let commands = &setup.server.app.commands;
        let now = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
        match how {
            "incomplete" => setup.result(command, 1).await,
            "failed" => {
                let failed = CommandResult::Failed {
                    message: "no room".into(),
                    reason: None,
                    warnings: vec![Warning {
                        path: "/home/me".into(),
                        message: "no room".into(),
                        reason: None,
                    }],
                };
                let answered = commands.answer(setup.new.id, id, failed, now);
                answered.await.unwrap();
            }
            "cancelled" => {
                commands.cancel(id, now).await.unwrap();
            }
            _ => commands
                .tidy(now + 400 * 24 * 60 * 60 * 1000)
                .await
                .unwrap(),
        }
        let there = setup.there().await;
        let there = there.iter().find(|job| job["id"] == *made).unwrap();
        assert_eq!(
            (&there["enabled"], &there["held"]),
            (&json!(false), &json!("restore_failed")),
            "{how}"
        );
        // The admin turns it on and it is a job like any other.
        let mut settings = there.clone();
        for key in ["id", "device_id", "held"] {
            settings.as_object_mut().unwrap().remove(key);
        }
        settings["enabled"] = true.into();
        let saved = setup.web("PUT", &format!("/jobs/{made}"), settings).await;
        assert!(saved.status < 300, "{}", saved.text);
        let there = setup.there().await;
        let there = there.iter().find(|job| job["id"] == *made).unwrap();
        assert!(
            there["enabled"] == true && there.get("held").is_none(),
            "{how}"
        );
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn it_is_all_or_nothing() {
    let setup = Setup::new("move-errors").await;
    let job = setup.job(json!(["/home/me"]), true).await;
    let plain = setup.job(json!(["/srv"]), true).await;
    setup.backed_up(job).await;
    let windows = enroll(&setup.server, &setup.cookie, "windows").await;
    let folder = |from: &str, to: &str| json!({ "from": from, "to": to });
    let good = folder("/home/me", "/home/you");
    for (jobs, folder, restore, status, code) in [
        (vec![plain, 99], Value::Null, false, 422, "move"),
        (vec![plain, plain], Value::Null, false, 422, "move"),
        (vec![], Value::Null, false, 422, "move"),
        (vec![plain], folder("home", "/x"), false, 422, "move"),
        (vec![plain], folder("/home", "C:/x"), false, 422, "move"),
        (vec![plain], folder("/home", "/a/../b"), false, 422, "move"),
        (
            vec![plain],
            folder("/home/me", "/home/me"),
            false,
            422,
            "move",
        ),
        (
            vec![plain],
            folder("/home/me", "/home/me/old"),
            false,
            422,
            "move",
        ),
        (
            vec![plain],
            folder("/home/me/old", "/home/me"),
            false,
            422,
            "move",
        ),
        (vec![plain], folder("/", "/old"), false, 422, "move"),
        // The first one could be, the agent does not know the second one.
        (vec![plain, job], good.clone(), true, 409, "unsupported"),
    ] {
        let refused = setup.moves(&jobs, folder, restore).await;
        assert_eq!((refused.status, refused.code()), (status, code), "{jobs:?}");
        assert!(setup.there().await.is_empty(), "{jobs:?}");
    }
    for (to, status) in [(setup.old.id, 422), (windows.id, 422), (99, 404)] {
        let body = json!({ "to_device": to, "jobs": [job], "folder": null, "restore": false,
            "request_id": request_id() });
        let path = format!("/devices/{}/move", setup.old.id);
        assert_eq!(setup.web("POST", &path, body).await.status, status, "{to}");
    }
    let body = json!({ "to_device": setup.new.id, "jobs": [job], "folder": null, "restore": false,
            "request_id": request_id() });
    assert_eq!(
        setup.web("POST", "/devices/99/move", body).await.status,
        404
    );

    // Two files of the backup would go to one place, whichever job brings them.
    setup.poll("moved").await;
    let other = setup.job(json!(["/home"]), true).await;
    let entries = vec![
        folder_at("/home"),
        folder_at("/home/you"),
        file("/home/you/a.txt", &[b"content"]),
    ];
    setup.backed_up_with(other, entries).await;
    for jobs in [vec![other], vec![job, other]] {
        let refused = setup.moves(&jobs, good.clone(), true).await;
        assert_eq!((refused.status, refused.code()), (422, "move"), "{jobs:?}");
        assert!(setup.there().await.is_empty());
    }

    // A folder the restore does not touch is fine, also with one.
    let fine = setup.moves(&[job], folder("/srv", "/data"), true).await;
    assert_eq!(fine.status, 200, "{}", fine.text);
    setup.server.stop().await;
}

/// Where names differ by more than case: Windows and macOS put both files in one place.
#[tokio::test]
async fn two_spellings_are_one_folder_where_the_platform_says_so() {
    for (platform, root, status) in [
        ("windows", "C:/Users", 422),
        ("macos", "/Users", 422),
        ("linux", "/Users", 200),
    ] {
        let setup = Setup::on(&format!("move-case-{platform}"), platform).await;
        setup.poll("moved").await;
        let at = |name: &str| format!("{root}/{name}");
        let me = setup.job(json!([at("me")]), true).await;
        let entries = vec![folder_at(&at("me")), file(&at("me/a"), &[b"content"])];
        setup.backed_up_with(me, entries).await;
        // `Zoe` lies far from where a search for `zOE` would look.
        let other = setup.job(json!([at("Zoe")]), true).await;
        let entries = vec![folder_at(&at("Zoe")), file(&at("Zoe/a"), &[b"content"])];
        setup.backed_up_with(other, entries).await;
        let folder = json!({ "from": at("me"), "to": at("zOE") });
        let moved = setup.moves(&[me, other], folder, true).await;
        assert_eq!(moved.status, status, "{platform}: {}", moved.text);
        if status == 422 {
            assert_eq!(moved.code(), "move");
            assert!(setup.there().await.is_empty());
        }
        setup.server.stop().await;
    }
}

/// Windows keeps them apart, and so does the agent when it renames.
#[tokio::test]
async fn a_sharp_s_is_not_two_of_them() {
    let setup = Setup::on("move-sharp", "windows").await;
    setup.poll("moved").await;
    // Those of the second pair are the Kelvin sign and a plain k.
    for (one, other) in [("Strau\u{df}", "STRAUSS"), ("\u{212a}", "k")] {
        let [one, other] = [one, other].map(|name| format!("C:/Users/{name}"));
        let inside = |at: &str| vec![folder_at(at), file(&format!("{at}/a"), &[b"content"])];
        let from = setup.job(json!([one]), true).await;
        setup.backed_up_with(from, inside(&one)).await;
        let there = setup.job(json!([other]), true).await;
        setup.backed_up_with(there, inside(&other)).await;
        let away = json!({ "from": one, "to": "D:/New" });
        let moved = setup.moves(&[from, there], away, true).await;
        assert_eq!(moved.status, 200, "{}", moved.text);
        let commands = setup.poll("moved").await;
        let target = |index: usize| {
            let id = &moved.body["restores"][index];
            let mut all = commands.iter();
            let command = all.find(|command| command["id"] == *id);
            command.unwrap()["target"]["type"].clone()
        };
        assert_eq!([target(0), target(1)], ["moved", "original"], "{one}");
        let beside = json!({ "from": one, "to": other });
        assert_eq!(setup.moves(&[from], beside.clone(), true).await.status, 200);
        let onto = setup.moves(&[from, there], beside, true).await;
        assert_eq!((onto.status, onto.code()), (422, "move"));
    }
    setup.server.stop().await;
}

/// The whole backup comes back, also what the job no longer names.
#[tokio::test]
async fn the_backup_decides_and_not_what_the_job_names_today() {
    let setup = Setup::new("move-changed").await;
    let both = |one: &str, other: &str| {
        let inside = |at: &str| vec![folder_at(at), file(&format!("{at}/a"), &[b"content"])];
        [inside(one), inside(other)].concat()
    };
    let job = setup.job(json!(["/home/me", "/home/you"]), true).await;
    let entries = both("/home/me", "/home/you");
    setup.backed_up_with(job, entries).await;
    let gone = setup.job(json!(["/home/me", "/srv"]), true).await;
    setup.backed_up_with(gone, both("/home/me", "/srv")).await;
    setup.poll("moved").await;
    for (job, path) in [(job, "/home/me"), (gone, "/srv")] {
        let settings = json!({
            "name": "Documents", "enabled": true, "paths": [path], "excludes": [],
            "schedules": [], "retention": { "keep_last": 3, "keep_days": null }
        });
        let saved = setup.web("PUT", &format!("/jobs/{job}"), settings).await;
        assert!(saved.status < 300, "{}", saved.text);
    }
    let folder = json!({ "from": "/home/me", "to": "/home/you" });
    let refused = setup.moves(&[job], folder.clone(), true).await;
    assert_eq!((refused.status, refused.code()), (422, "move"));
    assert!(setup.there().await.is_empty());
    // Its files would lie in the old folder otherwise.
    let moved = setup.moves(&[gone], folder, true).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    let target = &setup.poll("moved").await[0]["target"];
    assert_eq!(target["type"], "moved", "{target}");
    setup.server.stop().await;
}

/// The answer may get lost, and the admin sends the same again.
#[tokio::test]
async fn the_same_move_again_makes_nothing_twice() {
    let setup = Setup::new("move-again").await;
    let on = setup.job(json!(["/home/me"]), true).await;
    let off = setup.job(json!(["/home/me/docs"]), false).await;
    setup.backed_up(on).await;
    let entries = vec![
        folder_at("/home/me/docs"),
        file("/home/me/docs/a", &[b"content"]),
    ];
    setup.backed_up_with(off, entries).await;
    let first = setup.moves(&[on, off], Value::Null, true).await;
    assert_eq!(first.status, 200, "{}", first.text);
    let again = setup.moves(&[on, off], Value::Null, true).await;
    assert_eq!((again.status, &again.body), (200, &first.body));
    assert_eq!(setup.there().await.len(), 2);
    // Once it is over, a move is a new one.
    setup.result(&first.body["restores"][0], 1).await;
    let anew = setup.moves(&[on], Value::Null, true).await;
    assert_ne!(anew.body["jobs"][0], first.body["jobs"][0]);
    assert_eq!(setup.there().await.len(), 3);
    setup.server.stop().await;
}

/// Half a folder in a backup looks as if the rest was deleted, and pushes the good ones out.
#[tokio::test]
async fn nothing_backs_up_a_folder_that_is_still_being_restored() {
    let setup = Setup::new("move-half").await;
    let on = setup.job(json!(["/home/me"]), true).await;
    let off = setup.job(json!(["/home/me"]), false).await;
    setup.backed_up(on).await;
    setup.backed_up(off).await;
    let moved = setup.moves(&[on, off], Value::Null, true).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    let full = json!({ "kind": "full" });
    let start = |job: &Value| json!({ "job_id": job, "kind": "full", "trigger": "manual" });
    let settings = async |job: &Value, enabled: bool| {
        let there = setup.there().await;
        let mut settings = there.iter().find(|one| one["id"] == *job).unwrap().clone();
        for key in ["id", "device_id", "held"] {
            settings.as_object_mut().unwrap().remove(key);
        }
        settings["enabled"] = enabled.into();
        settings["name"] = "Renamed".into();
        settings
    };
    let jobs = moved.body["jobs"].as_array().unwrap();
    for job in jobs {
        // By hand, by the plan once it is on, and by the device itself.
        let run = format!("/jobs/{job}/run");
        let by_hand = setup.web("POST", &run, full.clone()).await;
        let path = format!("/jobs/{job}");
        let turned_on = setup.web("PUT", &path, settings(job, true).await).await;
        let token = &setup.new.token;
        let by_device = setup.server.agent("POST", "/runs", token, start(job)).await;
        for refused in [by_hand, turned_on, by_device] {
            let told = (refused.status, refused.code());
            assert_eq!(told, (409, "restoring_files"), "{}", refused.text);
        }
        // Everything else about it can be changed.
        let changed = setup.web("PUT", &path, settings(job, false).await).await;
        assert!(changed.status < 300, "{}", changed.text);
    }
    assert!(setup
        .there()
        .await
        .iter()
        .all(|job| job["enabled"] == false));

    // Not complete: the admin decides. Complete: as it was before.
    setup.result(&moved.body["restores"][0], 1).await;
    setup.result(&moved.body["restores"][1], 0).await;
    let there = setup.there().await;
    let held = |job: &Value| there.iter().find(|one| one["id"] == *job).unwrap();
    assert_eq!(held(&jobs[0])["held"], "restore_failed");
    assert!(held(&jobs[1]).get("held").is_none());
    assert_eq!(held(&jobs[1])["enabled"], false);
    for job in jobs {
        let run = format!("/jobs/{job}/run");
        let ordered = setup.web("POST", &run, full.clone()).await;
        assert_eq!(ordered.status, 200, "{}", ordered.text);
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn files_come_back_in_the_renamed_folder() {
    let setup = Setup::new("move-renamed").await;
    let mixed = setup.job(json!(["/home/me", "/data"]), true).await;
    setup.backed_up(mixed).await;
    let folder = json!({ "from": "/home/me", "to": "/home/you" });
    setup.poll("moved").await;
    let moved = setup.moves(&[mixed], folder.clone(), true).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    let there = setup.there().await;
    assert_eq!(there[0]["paths"], json!(["/home/you", "/data"]));
    assert_eq!(there[0]["held"], "restoring");
    let command = &setup.poll("moved").await[0];
    let target = json!({ "type": "moved", "from": "/home/me", "to": "/home/you" });
    assert_eq!(
        (&command["target"], &command["existing"], &command["paths"]),
        (&target, &json!("keep"), &json!([]))
    );
    // Gone back to an older version meanwhile, it could not read this and nothing beside it.
    assert!(setup.poll("").await.is_empty());
    assert_eq!(setup.there().await[0]["held"], "restore_failed");
    setup.server.stop().await;
}

#[tokio::test]
async fn one_backup_alone_is_not_restored_that_way() {
    let setup = Setup::new("move-restore-route").await;
    let job = setup.job(json!(["/home/me"]), true).await;
    let snapshot = setup.backed_up(job).await;
    setup.poll("moved").await;
    let request = json!({
        "device_id": setup.new.id, "paths": [], "existing": "keep",
        "target": { "type": "moved", "from": "/home/me", "to": "/home/you" }
    });
    let path = format!("/snapshots/{snapshot}/restore");
    let refused = setup.web("POST", &path, request).await;
    assert_eq!((refused.status, refused.code()), (422, "target"));
    assert!(setup.poll("moved").await.is_empty());
    setup.server.stop().await;
}

#[tokio::test]
async fn a_job_the_other_agent_cannot_do_is_refused_with_all_others() {
    let setup = Setup::new("move-features").await;
    let plain = setup.job(json!(["/srv"]), true).await;
    let hooked = setup.job(json!(["/home/me"]), true).await;
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.hooks', json('{\"before\":\"a\"}'))
         WHERE id = ?",
    )
    .bind(hooked)
    .execute(&setup.server.app.store.pool())
    .await
    .unwrap();
    let refused = setup.moves(&[plain, hooked], Value::Null, false).await;
    assert_eq!(
        (refused.status, refused.code()),
        (409, "unsupported"),
        "{}",
        refused.text
    );
    assert!(setup.there().await.is_empty());
    setup.server.stop().await;
}

#[tokio::test]
async fn the_same_request_again_makes_nothing_twice() {
    let test = "move-request";
    let mut setup = Setup::new(test).await;
    let job = setup.job(json!(["/home/me"]), true).await;
    let path = format!("/devices/{}/move", setup.old.id);
    let id = request_id();
    let body = |id: &str, job: i64| {
        json!({
            "to_device": setup.new.id, "jobs": [job], "folder": null, "restore": false,
            "request_id": id
        })
    };
    let (this, other) = (body(&id, job), body(&id, job + 1));
    // One that went wrong is not remembered: it can go right the next time.
    let wrong = setup.web("POST", &path, other.clone()).await;
    assert_eq!((wrong.status, wrong.code()), (422, "move"));
    let first = setup.web("POST", &path, this.clone()).await;
    assert_eq!(first.status, 200, "{}", first.text);
    let again = setup.web("POST", &path, this.clone()).await;
    assert_eq!((again.status, &again.body), (200, &first.body));
    let mixed = setup.web("POST", &path, other).await;
    assert_eq!((mixed.status, mixed.code()), (409, "request_used"));
    assert_eq!(setup.there().await.len(), 1);

    // Also when the line broke because the server stopped, and when the job is changed by now.
    setup.server.stop().await;
    let hold = std::time::Duration::from_millis(50);
    setup.server = Server::start_in(&folder_of(test), true, hold).await;
    let gone = format!("/jobs/{job}");
    assert_eq!(setup.web("DELETE", &gone, Value::Null).await.status, 204);
    let again = setup.web("POST", &path, this.clone()).await;
    assert_eq!((again.status, &again.body), (200, &first.body));
    assert_eq!(setup.there().await.len(), 1);
    for wrong in [
        "short",
        "with a space in it",
        "ü234567890123456",
        &"x".repeat(65),
    ] {
        let refused = setup.web("POST", &path, body_of(&this, wrong)).await;
        assert_eq!((refused.status, refused.code()), (422, "move"), "{wrong}");
    }

    // A day is promised; after more than a week it is forgotten.
    let count = async || -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM moves")
            .fetch_one(&setup.server.app.store.pool())
            .await
            .unwrap()
    };
    let day = 24 * 60 * 60 * 1000;
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    let now = i64::try_from(since.as_millis()).unwrap();
    setup.server.app.commands.tidy(now + day).await.unwrap();
    assert_eq!(count().await, 1);
    setup.server.app.commands.tidy(now + 8 * day).await.unwrap();
    assert_eq!(count().await, 0);
    setup.server.stop().await;
}

/// The line broke and the browser asks again while the first request still works.
#[tokio::test]
async fn the_same_request_at_the_same_time_makes_nothing_twice() {
    let setup = Setup::new("move-at-once").await;
    let job = setup.job(json!(["/home/me"]), true).await;
    let path = format!("/devices/{}/move", setup.old.id);
    let body = json!({
        "to_device": setup.new.id, "jobs": [job], "folder": null, "restore": false,
        "request_id": request_id()
    });
    let ask = || setup.web("POST", &path, body.clone());
    let (a, b, c, d) = tokio::join!(ask(), ask(), ask(), ask());
    for answer in [&a, &b, &c, &d] {
        assert_eq!((answer.status, &answer.body), (200, &a.body));
    }
    assert_eq!(setup.there().await.len(), 1);
    setup.server.stop().await;
}

fn body_of(body: &Value, id: &str) -> Value {
    let mut body = body.clone();
    body["request_id"] = id.into();
    body
}

#[tokio::test]
async fn a_job_waits_for_its_drive_only_where_the_agent_can() {
    let setup = Setup::new("move-drive").await;
    let job = setup.job(json!(["/media/photos"]), true).await;
    let waits = json!({ "volume": "7a1b", "every_hours": 24 });
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.on_connect', json(?))")
        .bind(waits.to_string())
        .execute(&setup.server.app.store.pool())
        .await
        .unwrap();
    let without = setup.moves(&[job], Value::Null, false).await;
    assert_eq!(without.status, 200, "{}", without.text);
    setup.poll("drives").await;
    let with = setup.moves(&[job], Value::Null, false).await;
    assert_eq!(with.status, 200, "{}", with.text);
    let there = setup.there().await;
    assert!(there[0].get("on_connect").is_none_or(Value::is_null));
    assert_eq!(there[1]["on_connect"], waits);
    setup.server.stop().await;
}

/// The disk it names stays with the old computer: the copy waits until the admin turns it on.
#[tokio::test]
async fn the_copy_of_a_job_of_a_whole_disk_begins_turned_off() {
    let setup = Setup::new("move-disk").await;
    sqlx::query("UPDATE devices SET features = 'image,disks,moved'")
        .execute(&setup.server.app.store.pool())
        .await
        .unwrap();
    let settings = json!({
        "name": "Disk", "enabled": true, "paths": [], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null },
        "image": { "source": "/dev/sda", "disk": { "serial": "S1", "bytes": 1 << 30 } }
    });
    let path = format!("/devices/{}/jobs", setup.old.id);
    let made = setup.web("POST", &path, settings).await;
    let job = made.body["id"].as_i64().expect(&made.text);
    let moved = setup.moves(&[job], Value::Null, false).await;
    assert_eq!(moved.status, 200, "{}", moved.text);
    let there = setup.there().await;
    assert_eq!(there[0]["enabled"], false);
    assert_eq!(there[0]["image"]["disk"]["serial"], "S1");
    setup.server.stop().await;
}
