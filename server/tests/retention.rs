//! What the server does by itself: deleting old backups and giving their space back.

use std::sync::Arc;

use hangar_backup_protocol::admin::SweepBlocked;
use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::{RunState, RunStats};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::store::{NewRun, StoreError};

mod common;
use common::backups::*;

async fn app(folders: &Folders) -> Arc<App> {
    let config = Config {
        address: "127.0.0.1:0".parse().unwrap(),
        data: folders.data(),
        config: folders.config(),
        tls: false,
        public_url: None,
        agents: None,
    };
    let store = folders.open().await.unwrap();
    Arc::new(App::new(store, &config, None).await.unwrap())
}

async fn keep_last(app: &App, job: i64, count: u32) {
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.retention.keep_last', ?) WHERE id = ?",
    )
    .bind(count)
    .bind(job)
    .execute(&app.store.pool())
    .await
    .unwrap();
}

/// A backup with one file that says how many files it has.
async fn back_up_files(app: &App, job: NewRun, content: &[u8], files: u64) -> i64 {
    let run = start(&app.store, job).await;
    put(&app.store, run, content).await.unwrap();
    let mut entries = home();
    entries.push(file("/home/me/file", &[content]));
    app.store.put_page(run, 0, entries).await.unwrap();
    let finish = FinishRun {
        stats: RunStats {
            files,
            ..RunStats::default()
        },
        ..end(RunState::Succeeded, 1)
    };
    app.store.finish_run(run, finish).await.unwrap();
    run.run
}

async fn left(app: &App) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1 ORDER BY id")
        .fetch_all(&app.store.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn old_backups_go_with_their_chunks_and_an_empty_one_pushes_none_out() {
    let folders = Folders::new("retention");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let mut ids = Vec::new();
    for content in [b"1", b"2", b"3"] {
        ids.push(back_up_files(&app, job, content, 5).await);
    }
    app.clean().await;
    assert_eq!(left(&app).await, ids, "no rule, nothing goes");

    keep_last(&app, job.job, 2).await;
    // While a backup runs nothing of its job is deleted.
    let run = start(&app.store, job).await;
    app.clean().await;
    assert_eq!(left(&app).await, ids);
    let failed = end(RunState::Failed, 0);
    app.store.finish_run(run, failed).await.unwrap();

    app.clean().await;
    assert_eq!(left(&app).await, ids[1..]);
    while folders.files("chunks").len() > 2 {
        app.clean().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for id in &ids[1..] {
        assert_eq!(read_back(&app.store, *id).await.len(), 1);
    }
    assert_eq!(app.sweep_blocked(), None);

    let empty = back_up_files(&app, job, b"4", 0).await;
    app.clean().await;
    assert_eq!(left(&app).await, [ids[1], ids[2], empty]);
}

#[tokio::test]
async fn a_damaged_backup_is_named_until_it_is_deleted() {
    let folders = Folders::new("retention-blocked");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let damaged = back_up(&app.store, job, &[b"one"]).await;
    std::fs::remove_file(&folders.files("pages")[0]).unwrap();
    let good = back_up(&app.store, job, &[b"two"]).await;
    app.clean().await;
    let blocked = SweepBlocked {
        snapshot_id: Some(damaged),
    };
    assert_eq!(app.sweep_blocked(), Some(blocked));
    assert_eq!(folders.files("chunks").len(), 2);
    app.store.delete_snapshot(damaged).await.unwrap();
    app.clean().await;
    assert_eq!(app.sweep_blocked(), None);
    assert_eq!(folders.files("chunks").len(), 1);
    assert_eq!(read_back(&app.store, good).await, [b"two"]);
    assert!(matches!(
        app.store.delete_snapshot(damaged).await,
        Err(StoreError::NoSnapshot(_))
    ));
}

/// The copy knows an older rule than the admin has set since.
#[tokio::test]
async fn an_older_copy_of_the_database_deletes_nothing_by_its_old_rules() {
    let folders = Folders::new("retention-older");
    let older = app(&folders).await;
    let job = add_job(&older.store, 1).await;
    keep_last(&older, job.job, 1).await;
    let mut ids = vec![back_up_files(&older, job, b"1", 5).await];
    Arc::into_inner(older).unwrap().store.close().await;
    let copy = std::fs::read(folders.data().join(DATABASE)).unwrap();

    let newer = app(&folders).await;
    keep_last(&newer, job.job, 100).await;
    for content in [b"2", b"3", b"4"] {
        ids.push(back_up_files(&newer, job, content, 5).await);
    }
    Arc::into_inner(newer).unwrap().store.close().await;
    std::fs::write(folders.data().join(DATABASE), copy).unwrap();

    let app = app(&folders).await;
    app.clean().await;
    assert_eq!(left(&app).await, ids);
    assert!(app.store.retention_held().await.unwrap());
    app.store.resume_retention().await.unwrap();
    app.clean().await;
    assert_eq!(left(&app).await, ids[3..]);
}

/// One device says that it has more files than there are numbers.
#[tokio::test]
async fn no_device_stops_the_retention_of_the_others() {
    let folders = Folders::new("retention-hostile");
    let app = app(&folders).await;
    let hostile = add_job(&app.store, 1).await;
    let job = add_job(&app.store, 2).await;
    for one in [hostile, job] {
        keep_last(&app, one.job, 1).await;
    }
    let bad = back_up_files(&app, hostile, b"x", u64::MAX).await;
    back_up_files(&app, job, b"1", 5).await;
    let newest = back_up_files(&app, job, b"2", 5).await;
    app.clean().await;
    assert_eq!(left(&app).await, [bad, newest]);
    // Also one that is in the database since before there was a limit.
    let stats = r#"UPDATE runs SET stats = '{"files":18446744073709551615}' WHERE id = ?"#;
    let changed = sqlx::query(stats).bind(bad);
    changed.execute(&app.store.pool()).await.unwrap();
    let last = back_up_files(&app, job, b"3", 5).await;
    app.clean().await;
    assert_eq!(left(&app).await, [bad, last]);
}

/// A backup that starts stops the sweep; the rest must not wait for a day.
#[tokio::test]
async fn an_interrupted_sweep_goes_on_soon() {
    let folders = Folders::new("retention-interrupted");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let old = back_up(&app.store, job, &[b"one"]).await;
    app.clean().await;
    app.store.delete_snapshot(old).await.unwrap();
    let run = start(&app.store, job).await;
    app.clean().await;
    assert_eq!(folders.files("chunks").len(), 1);
    assert_eq!(app.store.unswept().await.unwrap(), [old]);
    let failed = end(RunState::Failed, 0);
    app.store.finish_run(run, failed).await.unwrap();
    while !folders.files("chunks").is_empty() {
        app.clean().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(app.store.unswept().await.unwrap().is_empty());
}

/// The copy was made while the last backup ran, so the run itself is in it.
#[tokio::test]
async fn a_copy_made_during_a_backup_deletes_nothing_by_its_old_rules() {
    let folders = Folders::new("retention-copy-running");
    let older = app(&folders).await;
    let job = add_job(&older.store, 1).await;
    keep_last(&older, job.job, 1).await;
    let first = back_up_files(&older, job, b"1", 5).await;
    let run = start(&older.store, job).await;
    Arc::into_inner(older).unwrap().store.close().await;
    let copy = std::fs::read(folders.data().join(DATABASE)).unwrap();
    let newer = app(&folders).await;
    let database = newer.store.pool();
    let running = sqlx::query("UPDATE runs SET state = 'running', finished_ms = NULL WHERE id = ?");
    running.bind(run.run).execute(&database).await.unwrap();
    drop(database);
    // As good as the first one, so the old rule would let that go.
    let mut finish = end(RunState::Succeeded, 0);
    finish.stats.files = 5;
    newer.store.finish_run(run, finish).await.unwrap();
    Arc::into_inner(newer).unwrap().store.close().await;
    std::fs::write(folders.data().join(DATABASE), copy).unwrap();

    let app = app(&folders).await;
    app.clean().await;
    assert!(app.store.retention_held().await.unwrap());
    assert_eq!(left(&app).await, [first, run.run]);
}
