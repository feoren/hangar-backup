//! Manifests: an older copy of the database, or none at all, must never cost a backup.

use std::fs;
use std::path::PathBuf;

use hangar_backup_protocol::{BackupKind, RunState, Trigger};
use hangar_backup_server::app::App;
use hangar_backup_server::store::{KeyError, NewRun, Store, StoreError};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool};

mod common;
use common::backups::*;

impl Folders {
    fn manifest(&self, snapshot: i64) -> PathBuf {
        self.data()
            .join("manifests")
            .join(format!("{snapshot}.manifest"))
    }

    fn database(&self) -> PathBuf {
        self.data().join(DATABASE)
    }

    async fn rebuild(&self) -> Result<hangar_backup_server::store::Rebuilt, StoreError> {
        Store::rebuild(&self.data(), &self.config()).await
    }
}

async fn run_sql(folders: &Folders, sql: &'static str) {
    let pool = connect(&folders.database()).await;
    sqlx::query(sql).execute(&pool).await.unwrap();
    pool.close().await;
}

/// Somebody puts yesterday's copy of the database back. Without the manifests the next sweep would
/// delete today's backup, and the next run would take its number.
#[tokio::test]
async fn an_older_copy_of_the_database_costs_no_backup() {
    let folders = Folders::new("manifest-older");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let first = back_up(&store, job, &[b"one"]).await;
    store.close().await;
    let copy = fs::read(folders.database()).unwrap();

    let store = folders.open().await.unwrap();
    let second = back_up(&store, job, &[b"one", b"two"]).await;
    // A device and a job the copy has never heard of.
    let other = add_job(&store, 2).await;
    let third = back_up(&store, other, &[b"three"]).await;
    store.close().await;
    fs::write(folders.database(), copy).unwrap();

    let store = folders.open().await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    assert_eq!(read_back(&store, first).await, [b"one"]);
    assert_eq!(read_back(&store, second).await, [b"one", b"two"]);
    assert_eq!(read_back(&store, third).await, [b"three"]);
    assert!(start(&store, other).await.run > third);
}

/// What was deleted after the copy was made is listed again but has lost its files.
#[tokio::test]
async fn an_older_copy_does_not_bring_deleted_backups_back_as_good_ones() {
    let folders = Folders::new("manifest-deleted");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let first = back_up(&store, job, &[b"one"]).await;
    let second = back_up(&store, job, &[b"two"]).await;
    store.close().await;
    let copy = fs::read(folders.database()).unwrap();

    let store = folders.open().await.unwrap();
    store.delete_snapshot(first).await.unwrap();
    assert_eq!(store.unswept().await.unwrap(), [first]);
    assert!(folders.manifest(first).exists());
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
    assert!(!folders.manifest(first).exists());
    assert!(store.unswept().await.unwrap().is_empty());
    store.close().await;
    fs::write(folders.database(), copy).unwrap();

    let store = folders.open().await.unwrap();
    let error = store.sweep().await.unwrap_err();
    assert_eq!(error.blocking_snapshot(), Some(first), "{error}");
    assert!(!folders.manifest(first).exists());
    store.delete_snapshot(first).await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    assert_eq!(read_back(&store, second).await, [b"two"]);
}

#[tokio::test]
async fn a_job_or_device_takes_its_manifests_along() {
    let folders = Folders::new("manifest-cascade");
    let store = folders.open().await.unwrap();
    let jobs = [add_job(&store, 1).await, add_job(&store, 2).await];
    let first = back_up(&store, jobs[0], &[b"one"]).await;
    let second = back_up(&store, jobs[1], &[b"two"]).await;
    for (sql, id) in [
        ("DELETE FROM jobs WHERE id = ?", jobs[0].job),
        ("DELETE FROM devices WHERE id = ?", jobs[1].device),
    ] {
        sqlx::query(sql)
            .bind(id)
            .execute(&store.pool())
            .await
            .unwrap();
    }
    // Deleted backups stay deleted, also when the server stops before it swept.
    store.close().await;
    let store = folders.open().await.unwrap();
    assert!(store.page(first, 0).await.is_err());
    assert_eq!(done(store.sweep().await.unwrap()), (2, 2));
    assert!(!folders.manifest(first).exists() && !folders.manifest(second).exists());
}

#[tokio::test]
async fn a_lost_database_is_made_anew() {
    let folders = Folders::new("manifest-rebuild");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let first = back_up(&store, job, &[b"one", b"two"]).await;
    let here = NewRun {
        trigger: Trigger::Local,
        ..job
    };
    let second = back_up(&store, here, &[b"one"]).await;
    assert!(matches!(folders.rebuild().await, Err(StoreError::InUse(_))));
    store.close().await;
    assert!(matches!(
        folders.rebuild().await,
        Err(StoreError::DatabaseThere(_))
    ));
    fs::remove_file(folders.database()).unwrap();
    let error = folders.open().await.err();
    assert!(matches!(error, Some(StoreError::DatabaseLost(_))));

    let rebuilt = folders.rebuild().await.unwrap();
    assert_eq!(rebuilt.snapshots, 2);
    assert!(rebuilt.lost.is_empty() && rebuilt.damaged.is_empty());
    let store = folders.open().await.unwrap();
    assert_eq!(read_back(&store, first).await, [b"one", b"two"]);
    assert_eq!(read_back(&store, second).await, [b"one"]);
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    // Retention still knows which one somebody at the device started.
    let local: Vec<(i64, bool)> = sqlx::query_as("SELECT id, local FROM runs ORDER BY id")
        .fetch_all(&store.pool())
        .await
        .unwrap();
    assert_eq!(local, [(first, false), (second, true)]);
    // The device is known and need not send again what it has sent.
    let token: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM devices WHERE id = ?")
        .bind(job.device)
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(token, [1; 32]);
    let run = start(&store, job).await;
    assert!(run.run > second);
    let ids = [b"one", b"two"].map(|content| hangar_backup_protocol::ChunkId::of(content));
    let missing = store.missing_chunks(run, ids.to_vec()).await.unwrap();
    assert!(missing.is_empty());
}

/// An agent that stays on knows the last commands by their number and takes a new one under an old
/// number for done.
#[tokio::test]
async fn no_command_gets_a_number_from_before_the_database_was_lost_or_put_back() {
    let folders = Folders::new("manifest-commands");
    let order = async |app: &App, job: NewRun| {
        let ordered = app.commands.order_run(job.job, BackupKind::Full, 0);
        let id = ordered.await.unwrap().id;
        // Over, so the next one is not the same.
        sqlx::query("DELETE FROM commands")
            .execute(&app.store.pool())
            .await
            .unwrap();
        id
    };
    let server = app(&folders).await;
    let job = add_job(&server.store, 1).await;
    back_up(&server.store, job, &[b"one"]).await;
    close(server).await;
    let copy = fs::read(folders.database()).unwrap();

    let server = app(&folders).await;
    let mut last = 0;
    for _ in 0..3 {
        let id = order(&server, job).await;
        assert!(id > last, "{id} after {last}");
        last = id;
    }
    close(server).await;
    fs::write(folders.database(), copy).unwrap();
    let server = app(&folders).await;
    let id = order(&server, job).await;
    assert!(id > last, "{id} after {last} with the older database");
    last = id;
    close(server).await;

    fs::remove_file(folders.database()).unwrap();
    folders.rebuild().await.unwrap();
    let server = app(&folders).await;
    let id = order(&server, job).await;
    assert!(id > last, "{id} after {last} with the new database");
    // A clock that goes wrong does not take the numbers back.
    let ahead = id + 1_000_000_000;
    sqlx::query("UPDATE sqlite_sequence SET seq = ? WHERE name = 'commands'")
        .bind(ahead)
        .execute(&server.store.pool())
        .await
        .unwrap();
    close(server).await;
    let server = app(&folders).await;
    assert_eq!(order(&server, job).await, ahead + 1);
    close(server).await;
}

#[tokio::test]
async fn a_new_database_needs_the_right_key_and_names_what_it_lacks() {
    let folders = Folders::new("manifest-rebuild-damaged");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let mut snapshots = Vec::new();
    for content in [b"a", b"b", b"c"] {
        snapshots.push(back_up(&store, job, &[content]).await);
    }
    store.close().await;
    fs::remove_file(folders.database()).unwrap();

    let key = fs::read(folders.key_file()).unwrap();
    let other = Folders::new("manifest-rebuild-key");
    other.open().await.unwrap().close().await;
    fs::copy(other.key_file(), folders.key_file()).unwrap();
    let error = folders.rebuild().await.unwrap_err();
    assert!(matches!(error, StoreError::Key(KeyError::Wrong(_))));
    assert!(!folders.database().exists());
    fs::write(folders.key_file(), key).unwrap();

    // A manifest under the number of another one does not open.
    fs::copy(
        folders.manifest(snapshots[0]),
        folders.manifest(snapshots[2]),
    )
    .unwrap();
    for page in folders.files("pages") {
        fs::remove_file(page).unwrap();
    }
    let rebuilt = folders.rebuild().await.unwrap();
    assert_eq!(rebuilt.snapshots, 2);
    assert_eq!(rebuilt.lost, [snapshots[2]]);
    assert_eq!(rebuilt.damaged, [snapshots[1], snapshots[0]]);
    let store = folders.open().await.unwrap();
    assert!(matches!(
        store.sweep().await,
        Err(StoreError::ManifestDamaged(id)) if id == snapshots[2]
    ));
    assert_eq!(folders.files("chunks").len(), 3);
    assert!(start(&store, job).await.run > snapshots[2]);
}

/// The server ends after the manifest is written and before the database has it.
#[tokio::test]
async fn a_backup_that_only_lacks_its_end_in_the_database_counts() {
    let folders = Folders::new("manifest-crash");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    store.close().await;
    run_sql(
        &folders,
        "UPDATE runs SET state = 'running', has_snapshot = 0, pages = NULL",
    )
    .await;
    run_sql(&folders, "DELETE FROM gone_snapshots").await;
    fs::write(
        folders.data().join("manifests/9.manifest.new"),
        b"half written",
    )
    .unwrap();
    let store = folders.open().await.unwrap();
    assert_eq!(read_back(&store, snapshot).await, [b"one"]);
    // The start gives the run up first, and that must not stay with a good backup.
    let run: (String, Option<String>) = sqlx::query_as("SELECT state, ended_by FROM runs")
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(run, ("succeeded".to_owned(), None));
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    assert!(!folders.data().join("manifests/9.manifest.new").exists());
}

#[tokio::test]
async fn backups_without_a_manifest_get_one_and_swapped_lists_stop_the_sweep() {
    let folders = Folders::new("manifest-missing");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let first = back_up(&store, job, &[b"one"]).await;
    let second = back_up(&store, job, &[b"two"]).await;
    fs::remove_file(folders.manifest(first)).unwrap();
    fs::write(folders.manifest(second), b"damaged").unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    assert!(folders.manifest(first).exists());
    assert!(fs::metadata(folders.manifest(second)).unwrap().len() > 100);

    sqlx::query("UPDATE run_pages SET object = (SELECT object FROM run_pages WHERE run_id = ?)")
        .bind(second)
        .execute(&store.pool())
        .await
        .unwrap();
    assert!(matches!(
        store.sweep().await,
        Err(StoreError::Swapped(id)) if id == first
    ));
    assert_eq!(folders.files("chunks").len(), 2);
}

#[tokio::test]
async fn manifests_tell_nothing_without_the_key() {
    let folders = Folders::new("manifest-secret");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    let bytes = fs::read(folders.manifest(snapshot)).unwrap();
    for word in [&b"linux"[..], b"paths", b"succeeded"] {
        assert!(!bytes.windows(word.len()).any(|part| part == word));
    }
}

/// A run that ignores its cancel would block every sweep for good.
#[tokio::test]
async fn a_cancelled_run_that_goes_on_is_ended() {
    let folders = Folders::new("cancel-ignored");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    store.cancel_run(run.run).await.unwrap();
    assert!(store
        .progress(run, &Default::default(), false)
        .await
        .unwrap());
    assert!(store.fail_runs(0).await.unwrap().is_empty());
    let cancelled_before = sqlx::query("UPDATE runs SET cancel_ms = 5, sign_ms = 1000");
    cancelled_before.execute(&store.pool()).await.unwrap();
    store.cancel_run(run.run).await.unwrap();
    assert_eq!(store.fail_runs(10).await.unwrap(), [run.run]);
    let finished = store.finish_run(run, end(RunState::Succeeded, 0)).await;
    assert!(matches!(finished, Err(StoreError::NotRunning(_))));
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
}

/// Whoever takes a device out must not find it connected again: not with an old file that somebody
/// put back, and not because its manifests still lay there when the database was lost.
#[tokio::test]
async fn a_removed_device_does_not_come_back_with_its_manifest() {
    let folders = Folders::new("manifest-removed-device");
    let store = folders.open().await.unwrap();
    let stolen = add_job(&store, 1).await;
    let other = add_job(&store, 2).await;
    let snapshot = back_up(&store, stolen, &[b"one"]).await;
    let kept = back_up(&store, other, &[b"two"]).await;
    let old = fs::read(folders.manifest(snapshot)).unwrap();
    // A backup is running, so no sweep can.
    start(&store, other).await;
    sqlx::query("DELETE FROM devices WHERE id = ?")
        .bind(stolen.device)
        .execute(&store.pool())
        .await
        .unwrap();
    store.drop_gone().await.unwrap();
    assert!(!folders.manifest(snapshot).exists());
    store.close().await;

    let store = folders.open().await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
    store.close().await;
    fs::write(folders.manifest(snapshot), &old).unwrap();
    let store = folders.open().await.unwrap();
    let devices = "SELECT COUNT(*) FROM devices";
    let count: i64 = sqlx::query_scalar(devices)
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert!(!folders.manifest(snapshot).exists());
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    assert_eq!(read_back(&store, kept).await, [b"two"]);
}

#[tokio::test]
async fn a_rebuild_names_every_backup_that_lacks_a_shared_page() {
    let folders = Folders::new("manifest-shared-page");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let first = back_up(&store, job, &[b"same"]).await;
    let second = back_up(&store, job, &[b"same"]).await;
    store.close().await;
    fs::remove_file(folders.database()).unwrap();
    fs::remove_file(&folders.files("pages")[0]).unwrap();
    let rebuilt = folders.rebuild().await.unwrap();
    assert_eq!(rebuilt.damaged, [second, first]);
    assert_eq!(rebuilt.devices, ["d"]);
}

#[tokio::test]
async fn a_manifest_nobody_can_use_is_given_up_on_request_only() {
    let folders = Folders::new("manifest-discard");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let good = back_up(&store, job, &[b"one"]).await;
    fs::write(folders.manifest(7), b"damaged").unwrap();
    // None of ours: no number, or one that would use up those of the runs.
    for name in ["9223372036854775807", "-1", "0", "007", "x"] {
        let path = folders.data().join(format!("manifests/{name}.manifest"));
        fs::write(path, b"").unwrap();
    }
    store.close().await;
    let store = folders.open().await.unwrap();
    assert!(matches!(
        store.sweep().await,
        Err(StoreError::ManifestDamaged(7))
    ));
    for wrong in [good, 8] {
        assert!(matches!(
            store.discard_manifest(wrong).await,
            Err(StoreError::NotDiscarded(id)) if id == wrong
        ));
    }
    store.discard_manifest(7).await.unwrap();
    assert!(!folders.manifest(7).exists());
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    let next = start(&store, job).await.run;
    assert!(next > 7 && next > good, "{next}");
}

/// A file with a huge number must not push the runs beyond what a manifest may be called.
#[tokio::test]
async fn no_file_name_uses_up_the_numbers_of_the_runs() {
    let folders = Folders::new("manifest-huge");
    folders.open().await.unwrap().close().await;
    let copy = fs::read(folders.database()).unwrap();
    const MAX: i64 = 1 << 53;
    // Both are ahead of the clock.
    for id in [1 << 42, MAX] {
        fs::write(folders.manifest(id), b"").unwrap();
        let store = folders.open().await.unwrap();
        assert!(store.sweep().await.is_err());
        store.discard_manifest(id).await.unwrap();
        store.close().await;
    }
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    // At most a million for each start and each sweep, on top of the time of the start.
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
    assert!(snapshot <= now + 4_000_001, "{snapshot}");
    assert!(snapshot < MAX);
    store.close().await;
    fs::write(folders.database(), copy).unwrap();
    let store = folders.open().await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    assert_eq!(read_back(&store, snapshot).await, [b"one"]);
}

#[tokio::test]
async fn a_backup_because_of_a_drive_is_still_one_after_the_database_is_made_anew() {
    let folders = Folders::new("manifest-connected");
    let store = folders.open().await.unwrap();
    let job = NewRun {
        trigger: Trigger::Connected,
        ..add_job(&store, 1).await
    };
    let snapshot = back_up(&store, job, &[b"one"]).await;
    let connected = "SELECT connected, started_by FROM runs WHERE id = ?";
    let of = async |store: &Store| -> (bool, String) {
        sqlx::query_as(connected)
            .bind(snapshot)
            .fetch_one(&store.pool())
            .await
            .unwrap()
    };
    let before = of(&store).await;
    assert!(before.0);
    store.close().await;
    fs::remove_file(folders.database()).unwrap();
    folders.rebuild().await.unwrap();
    let store = folders.open().await.unwrap();
    assert_eq!(of(&store).await, before);
    assert_eq!(read_back(&store, snapshot).await, [b"one"]);
    store.close().await;
}

fn journal(database: &std::path::Path) -> u64 {
    let journal = PathBuf::from(format!("{}-wal", database.display()));
    fs::metadata(journal).map_or(0, |file| file.len())
}

/// Whoever copies the one file after the server stopped has all of it. SQLite alone does that only
/// when the last connection closes, and of two that close at once none is the last.
#[tokio::test]
async fn a_closed_database_is_whole_without_its_journal() {
    let folders = Folders::new("manifest-journal");
    let store = folders.open().await.unwrap();
    let other = connect(&folders.database()).await;
    let count = sqlx::query("SELECT COUNT(*) FROM runs");
    count.execute(&other).await.unwrap();
    let job = add_job(&store, 1).await;
    back_up(&store, job, &[b"one"]).await;
    store.close().await;
    assert_eq!(journal(&folders.database()), 0);
    other.close().await;
}

#[tokio::test]
async fn a_database_made_anew_is_whole_every_time() {
    let folders = Folders::new("manifest-again");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    store.close().await;
    for _ in 0..5 {
        fs::remove_file(folders.database()).unwrap();
        assert_eq!(folders.rebuild().await.unwrap().snapshots, 1);
        for end in ["-wal", "-shm"] {
            let left = format!("{}.new{end}", folders.database().display());
            assert!(!fs::exists(&left).unwrap(), "{left}");
        }
        let pool = connect(&folders.database()).await;
        let runs: Vec<i64> = sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(runs, [snapshot]);
        pool.close().await;
    }
    let store = folders.open().await.unwrap();
    assert_eq!(read_back(&store, snapshot).await, [b"one"]);
}

/// 0.1.0 could leave a database without a single table behind, and then neither started nor made it
/// anew.
#[tokio::test]
async fn a_database_with_nothing_in_it_is_made_anew_and_any_other_is_left_alone() {
    let folders = Folders::new("manifest-nothing");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    store.close().await;
    let whole = fs::read(folders.database()).unwrap();

    fs::remove_file(folders.database()).unwrap();
    let empty = SqliteConnectOptions::new()
        .filename(folders.database())
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal);
    let pool = SqlitePool::connect_with(empty).await.unwrap();
    pool.close().await;
    let nothing = fs::read(folders.database()).unwrap();
    assert!(!nothing.is_empty());

    // Something of somebody, and what cannot be read as a database.
    run_sql(&folders, "CREATE TABLE notes (text TEXT)").await;
    let foreign = fs::read(folders.database()).unwrap();
    for other in [&foreign[..], b"no database at all", &whole] {
        fs::write(folders.database(), other).unwrap();
        let refused = folders.rebuild().await;
        assert!(matches!(refused, Err(StoreError::DatabaseThere(_))));
        assert!(fs::read(folders.database()).unwrap() == other);
    }
    fs::write(folders.database(), nothing).unwrap();
    let error = folders.open().await.err();
    assert!(matches!(error, Some(StoreError::DatabaseLost(_))));
    assert_eq!(folders.rebuild().await.unwrap().snapshots, 1);
    let store = folders.open().await.unwrap();
    assert_eq!(read_back(&store, snapshot).await, [b"one"]);
}
