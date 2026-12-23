//! The check of the store: finds damage, names the backups, and takes what is whole from the copy.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::watch::{CheckResult, CheckSettings, CheckStatus};
use hangar_backup_protocol::{ChunkId, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::check::CheckError;
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::Server;

const DAY: i64 = 24 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

async fn status(app: &App) -> CheckStatus {
    app.check.status(&app.store).await.unwrap()
}

/// A whole check.
async fn check(app: &App) -> CheckResult {
    app.check.start(now_ms()).await.unwrap();
    app.check.round(app.around()).await.unwrap();
    let status = status(app).await;
    assert_eq!(status.running, None);
    status.last.unwrap()
}

/// Backs up one file and returns the snapshot and the files its chunk and its list lie in.
async fn one(folders: &Folders, app: &App, job: u8, content: &[u8]) -> (i64, [PathBuf; 2]) {
    let before = ["chunks", "pages"].map(|kind| folders.files(kind));
    let job = add_job(&app.store, job).await;
    let snapshot = back_up(&app.store, job, &[content]).await;
    let new = ["chunks", "pages"].map(|kind| {
        let mut files = folders.files(kind);
        files.retain(|file| !before.concat().contains(file));
        files.pop().unwrap()
    });
    (snapshot, new)
}

/// One bit is another one.
fn spoil(file: &Path) {
    let mut bytes = fs::read(file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    fs::write(file, bytes).unwrap();
}

async fn with_copy(test: &str) -> (Folders, Arc<App>) {
    let folders = Folders::new(test);
    let copy = folders.0.join("copy");
    fs::create_dir_all(&copy).unwrap();
    let app = app_with_copy(&folders, Some(copy)).await;
    let settings = json!({ "target": { "type": "folder" }, "keep_deleted_days": 30 });
    let settings = serde_json::from_value(settings).unwrap();
    app.copy.save(settings).await.unwrap();
    app.copy.prepare(&app.store, &app.outgoing).await.unwrap();
    (folders, app)
}

async fn copy(app: &App) {
    app.copy.start().await.unwrap();
    let stopping = app.around().stopping;
    let round = app.copy.round(&app.store, &app.outgoing, stopping);
    round.await.unwrap();
    let status = app.copy.status(&app.store).await.unwrap();
    assert_eq!(status.error, None);
}

#[tokio::test]
async fn damage_is_named_by_backup_until_it_is_gone() {
    let folders = Folders::new("check-damage");
    let app = app(&folders).await;
    let (sound, _) = one(&folders, &app, 1, b"sound").await;
    let (changed, [chunk, _]) = one(&folders, &app, 2, b"changed").await;
    let (missing, [gone, _]) = one(&folders, &app, 3, b"missing").await;
    let (listless, [_, list]) = one(&folders, &app, 4, b"listless").await;
    let result = check(&app).await;
    assert_eq!((result.damaged, result.checked), (0, 8));
    assert!(result.bytes > 0 && result.snapshots.is_empty());

    spoil(&chunk);
    fs::remove_file(&gone).unwrap();
    spoil(&list);
    let result = check(&app).await;
    assert_eq!((result.damaged, result.repaired), (3, 0));
    assert_eq!(result.snapshots, [listless, missing, changed]);

    // The device is asked for the changed chunk again, although the server has its file.
    let job = add_job(&app.store, 5).await;
    let run = start(&app.store, job).await;
    let id = ChunkId::of(b"changed");
    let asked = app.store.missing_chunks(run, vec![id]).await.unwrap();
    assert_eq!(asked, [id]);
    let failed = end(RunState::Failed, 0);
    app.store.finish_run(run, failed).await.unwrap();
    back_up(&app.store, job, &[b"changed"]).await;
    app.check.recheck(app.around(), true).await.unwrap();
    let result = status(&app).await.last.unwrap();
    assert_eq!(result.damaged, 2);
    assert_eq!(result.snapshots, [listless, missing]);
    assert_eq!(read_back(&app.store, changed).await, [b"changed"]);

    for id in [listless, missing] {
        app.store.delete_snapshot(id).await.unwrap();
    }
    app.check.recheck(app.around(), true).await.unwrap();
    let result = status(&app).await.last.unwrap();
    assert_eq!((result.damaged, result.snapshots), (0, vec![]));
    assert_eq!(read_back(&app.store, sound).await, [b"sound"]);
}

#[tokio::test]
async fn the_copy_heals_only_with_what_is_whole() {
    let (folders, app) = with_copy("check-heal").await;
    let (first, [chunk, list]) = one(&folders, &app, 1, b"first").await;
    let (second, [other, _]) = one(&folders, &app, 2, b"second").await;
    copy(&app).await;
    let before = [&chunk, &list].map(|file| fs::read(file).unwrap());
    spoil(&chunk);
    fs::remove_file(&list).unwrap();
    let result = check(&app).await;
    assert_eq!((result.damaged, result.repaired), (0, 2));
    assert_eq!([&chunk, &list].map(|file| fs::read(file).unwrap()), before);
    assert_eq!(read_back(&app.store, first).await, [b"first"]);

    // In the copy lies something else under this name: a sound object, but another one.
    let copied = |file: &Path| {
        let below = file.strip_prefix(folders.data()).unwrap();
        folders.0.join("copy").join(below)
    };
    let sound = fs::read(copied(&other)).unwrap();
    fs::copy(copied(&chunk), copied(&other)).unwrap();
    spoil(&other);
    let spoiled = fs::read(&other).unwrap();
    let result = check(&app).await;
    assert_eq!((result.damaged, result.repaired), (1, 0));
    assert_eq!(result.snapshots, [second]);
    assert_eq!(fs::read(&other).unwrap(), spoiled);

    fs::write(copied(&other), sound).unwrap();
    app.check.recheck(app.around(), true).await.unwrap();
    let result = status(&app).await.last.unwrap();
    assert_eq!((result.damaged, result.repaired), (0, 1));
    assert_eq!(read_back(&app.store, second).await, [b"second"]);
}

/// The names of a large store are not in memory all at once.
#[tokio::test]
async fn a_check_in_parts_looks_at_every_chunk_once() {
    let folders = Folders::new("check-parts");
    let mut app = Arc::into_inner(app(&folders).await).unwrap();
    app.check.set_part(3);
    let job = add_job(&app.store, 1).await;
    let contents: Vec<Vec<u8>> = (0..10_u8).map(|byte| vec![byte; 9]).collect();
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let snapshot = back_up(&app.store, job, &contents).await;
    back_up(&app.store, job, &contents[..4]).await;
    let result = check(&app).await;
    assert_eq!((result.damaged, result.checked), (0, 12));
    let mut files = folders.files("chunks");
    files.sort();
    spoil(&files[0]);
    fs::remove_file(&files[9]).unwrap();
    let result = check(&app).await;
    assert_eq!((result.damaged, result.checked), (2, 12));
    assert!(result.snapshots.contains(&snapshot));
}

/// A server that stops in between goes on after the chunk it looked at last.
#[tokio::test]
async fn a_restart_goes_on_where_it_was() {
    let folders = Folders::new("check-resume");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let contents: Vec<Vec<u8>> = (0..20_u8).map(|byte| vec![byte; 9]).collect();
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let snapshot = back_up(&app.store, job, &contents).await;
    let mut names: Vec<String> = folders
        .files("chunks")
        .iter()
        .map(|file| file.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    // One that was looked at before the restart, and one that was not.
    for name in [&names[2], &names[15]] {
        spoil(&folders.data().join("chunks").join(&name[..2]).join(name));
    }
    app.check.start(now_ms()).await.unwrap();
    let again = app.check.start(now_ms()).await;
    assert!(matches!(again, Err(CheckError::Running)));
    let bytes: Vec<u8> = (0..32)
        .map(|at| u8::from_str_radix(&names[9][at * 2..at * 2 + 2], 16).unwrap())
        .collect();
    sqlx::query("UPDATE check_state SET after = ?, checked = 11, total = 21")
        .bind(bytes)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let running = status(&app).await.running.unwrap();
    assert_eq!((running.checked, running.total), (11, 21));
    close(app).await;

    let app = self::app(&folders).await;
    app.check.round(app.around()).await.unwrap();
    let result = status(&app).await.last.unwrap();
    assert_eq!((result.checked, result.damaged), (21, 1));
    assert_eq!(result.snapshots, [snapshot]);

    // One that is told to stop is not done.
    app.check.start(now_ms()).await.unwrap();
    app.around().stopping.send_replace(true);
    app.check.round(app.around()).await.unwrap();
    assert!(status(&app).await.running.is_some());
}

/// While the check goes on, backups end, are deleted and swept. None of that is damage.
#[tokio::test]
async fn what_a_sweep_deletes_is_no_damage() {
    async fn round(app: &App, job: hangar_backup_server::store::NewRun, round: u32) -> i64 {
        let contents: Vec<_> = (0..40)
            .map(|file| format!("{round} {file}").into_bytes())
            .collect();
        let contents: Vec<_> = contents.iter().map(Vec::as_slice).collect();
        back_up(&app.store, job, &contents).await
    }
    let folders = Folders::new("check-sweep");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let mut old = Vec::new();
    for number in 0..4 {
        old.push(round(&app, job, number).await);
    }
    app.check.start(now_ms()).await.unwrap();
    let work = async {
        for (number, id) in (4..).zip(&old) {
            round(&app, job, number).await;
            app.store.delete_snapshot(*id).await.unwrap();
            assert_eq!(done(app.store.sweep().await.unwrap()), (40, 1));
        }
    };
    let (checked, ()) = tokio::join!(app.check.round(app.around()), work);
    checked.unwrap();
    let result = status(&app).await.last.unwrap();
    assert_eq!((result.damaged, result.snapshots), (0, vec![]));
}

#[tokio::test]
async fn a_check_comes_by_itself_when_it_is_time() {
    let folders = Folders::new("check-due");
    let app = app(&folders).await;
    let round = async || app.check.round(app.around()).await.unwrap();
    round().await;
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"one"]).await;
    round().await;
    assert_eq!(status(&app).await.last, None, "nothing is old yet");
    age(&app, job.job, 31).await;
    round().await;
    assert!(status(&app).await.last.is_some());
    // Marks the last one, so a new one shows.
    let mark = "UPDATE check_state SET started_ms = started_ms - ?,
                  last = json_set(last, '$.started_ms', 0)";
    for (every_days, comes) in [(Some(30), false), (None, false), (Some(1), true)] {
        app.check.save(CheckSettings { every_days }).await.unwrap();
        sqlx::query(mark)
            .bind(2 * DAY)
            .execute(&app.store.pool())
            .await
            .unwrap();
        round().await;
        let last = status(&app).await.last.unwrap();
        assert_eq!(last.started_at > 0, comes, "{every_days:?}");
    }
    for days in [0, 366] {
        let every_days = Some(days);
        let refused = app.check.save(CheckSettings { every_days }).await;
        assert!(matches!(refused, Err(CheckError::Days)));
    }
}

#[tokio::test]
async fn the_web_interface_starts_a_check_and_sees_its_end() {
    let server = Server::start("check-web").await;
    let cookie = server.set_up().await;
    let web = async |method, path, body| server.web(method, path, &cookie, body).await;
    let job = add_job(&server.app.store, 1).await;
    back_up(&server.app.store, job, &[b"one"]).await;
    let shown = web("GET", "/check", Value::Null).await;
    let expected = json!({ "settings": { "every_days": 30 }, "running": null, "last": null });
    assert_eq!(shown.body, expected);
    let answer = web("PUT", "/check", json!({ "every_days": 0 })).await;
    assert_eq!((answer.status, answer.code()), (422, "check"));
    let answer = web("PUT", "/check", json!({ "every_days": null })).await;
    assert_eq!(answer.status, 204);
    let answer = web("POST", "/check/start", Value::Null).await;
    assert_eq!(answer.status, 204);
    let mut shown = web("GET", "/check", Value::Null).await;
    for _ in 0..200 {
        if shown.body["running"].is_null() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        shown = web("GET", "/check", Value::Null).await;
    }
    assert_eq!(shown.body["last"]["checked"], 2);
    assert_eq!(shown.body["last"]["damaged"], 0);
    let answer = server.web("GET", "/check", "", Value::Null).await;
    assert_eq!(answer.status, 401);
    server.stop().await;
}
