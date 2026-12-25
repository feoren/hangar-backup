//! The second copy: a new server comes out of it, and nothing wrong goes into it or away from it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::Method;
use hangar_backup_protocol::watch::{CopyError, CopySettings, CopyStatus};
use hangar_backup_protocol::RunState;
use hangar_backup_server::app::App;
use hangar_backup_server::copy::CopyingError;
use hangar_backup_server::store::faults::{hold_up, Point};
use hangar_backup_server::store::{NewRun, Store, Sweep};
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::fakes::{S3, S3_SECRET, S3_USER};
use common::Server;

const MARKER: &str = "hangar-backup-copy.json";
const DAY: i64 = 24 * 60 * 60 * 1000;

impl Folders {
    fn copy(&self) -> PathBuf {
        self.0.join("copy")
    }
}

fn folder_target(days: u32) -> CopySettings {
    settings(json!({ "type": "folder" }), days)
}

fn settings(target: Value, days: u32) -> CopySettings {
    serde_json::from_value(json!({ "target": target, "keep_deleted_days": days })).unwrap()
}

fn bucket(s3: &S3) -> Value {
    json!({
        "type": "s3", "endpoint": format!("http://{}", s3.address), "region": "home",
        "bucket": "backups", "prefix": "nas/one", "access_key": S3_USER, "secret_key": S3_SECRET
    })
}

/// The server with an empty folder for the copy, which is set but not prepared.
async fn with_folder(test: &str) -> (Folders, Arc<App>) {
    let folders = Folders::new(test);
    fs::create_dir_all(folders.copy()).unwrap();
    let app = app_with_copy(&folders, Some(folders.copy())).await;
    app.copy.save(folder_target(30)).await.unwrap();
    (folders, app)
}

async fn prepare(app: &App) -> Result<(), CopyingError> {
    app.copy.prepare(&app.store, &app.outgoing).await
}

/// One round, as if somebody asked for it.
async fn copy(app: &App) -> CopyStatus {
    app.copy.start().await.unwrap();
    look(app).await
}

/// One round only if it is due.
async fn look(app: &App) -> CopyStatus {
    let stopping = app.around().stopping;
    let round = app.copy.round(&app.store, &app.outgoing, stopping);
    round.await.unwrap();
    let status = app.copy.status(&app.store).await.unwrap();
    assert!(status.running.is_none());
    status
}

/// The files of the store without what is only of this machine.
fn own_files(folders: &Folders) -> BTreeSet<String> {
    ["chunks", "pages", "manifests"]
        .into_iter()
        .flat_map(|part| {
            let files = tree(&folders.data().join(part)).into_keys();
            files.map(move |path| format!("{part}/{path}"))
        })
        .collect()
}

/// Without the marker, which is another one after each round.
fn without_marker(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = tree(folder);
    files.remove(MARKER);
    files
}

fn copied_files(folders: &Folders) -> BTreeSet<String> {
    let files = tree(&folders.copy()).into_keys();
    files.filter(|path| path != MARKER).collect()
}

/// The folders of a new server with the same key and these files, still without a database.
fn unpacked(test: &str, files: BTreeMap<String, Vec<u8>>, recovery_key: &str) -> Folders {
    let fresh = Folders::new(test);
    fs::create_dir_all(fresh.config()).unwrap();
    for (path, bytes) in files {
        let target = fresh.data().join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes).unwrap();
    }
    fs::write(fresh.key_file(), format!("{recovery_key}\n")).unwrap();
    fresh
}

/// The same with the database made from the files.
async fn rebuilt(
    test: &str,
    files: BTreeMap<String, Vec<u8>>,
    recovery_key: &str,
    snapshots: usize,
) -> Folders {
    let fresh = unpacked(test, files, recovery_key);
    let rebuilt = Store::rebuild(&fresh.data(), &fresh.config())
        .await
        .unwrap();
    assert_eq!(rebuilt.snapshots, snapshots);
    assert!(rebuilt.lost.is_empty() && rebuilt.damaged.is_empty());
    fresh
}

/// What lies in the configuration; Windows does not let the lock of the running server be read.
fn config_files(folders: &Folders) -> Vec<(std::ffi::OsString, Option<Vec<u8>>)> {
    let entries = fs::read_dir(folders.config()).unwrap().map(Result::unwrap);
    let mut files: Vec<_> = entries
        .map(|entry| (entry.file_name(), fs::read(entry.path()).ok()))
        .collect();
    files.sort();
    files
}

/// The link alone; what it leads to stays.
fn remove_link(link: &Path) {
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
}

/// A copy of the whole server, as of a virtual machine. `source` must be closed.
fn cloned(test: &str, source: &Folders) -> Folders {
    let clone = Folders::new(test);
    for (from, to) in [
        (source.data(), clone.data()),
        (source.config(), clone.config()),
    ] {
        for (path, bytes) in tree(&from) {
            let target = to.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, bytes).unwrap();
        }
    }
    clone
}

/// Makes the deleted backups that only the copy still has old enough to go.
async fn days_later(app: &App) {
    sqlx::query("UPDATE copied_manifests SET gone_ms = gone_ms - ?")
        .bind(31 * DAY)
        .execute(&app.store.pool())
        .await
        .unwrap();
}

/// A new machine: only the copy and the recovery key are left.
#[tokio::test]
async fn a_new_server_comes_out_of_the_copy() {
    let (folders, app) = with_folder("copy-restore").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let large = vec![7; 300_000];
    let first = back_up(&app.store, job, &[b"one", &large]).await;
    let second = back_up(&app.store, job, &[b"one", b"two"]).await;
    app.store.keep_snapshot(first, "tax").await.unwrap();
    let status = copy(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 2));
    assert!(status.complete_at.is_some());
    assert_eq!(own_files(&folders), copied_files(&folders));
    let recovery_key = app.store.recovery_key();
    close(app).await;

    let copied = tree(&folders.copy());
    let fresh = rebuilt("copy-restore-new", copied, recovery_key.as_str(), 2).await;
    let app = self::app(&fresh).await;
    assert_eq!(read_back(&app.store, first).await, [b"one".to_vec(), large]);
    assert_eq!(read_back(&app.store, second).await, [b"one", b"two"]);
    // Name, times and rights as well.
    let entries = app.store.page(second, 0).await.unwrap().unwrap();
    assert_eq!(entries[3], file("/home/me/00000.txt", &[b"one"]));
    let kept = app.jobs.run(first).await.unwrap().kept;
    assert_eq!(kept.as_deref(), Some("tax"));
    // It goes on as a server.
    let third = back_up(&app.store, job, &[b"three"]).await;
    assert!(third > second);
}

/// The server after it lost its database, which it makes anew, with the copy set but not prepared.
async fn without_its_database(folders: &Folders, app: Arc<App>, target: Value) -> Arc<App> {
    close(app).await;
    fs::remove_file(folders.data().join(DATABASE)).unwrap();
    Store::rebuild(&folders.data(), &folders.config())
        .await
        .unwrap();
    let app = app_with_copy(folders, Some(folders.copy())).await;
    app.copy.save(settings(target, 30)).await.unwrap();
    app
}

/// Two backups, of which only the copy still has the second one.
async fn deleted_but_copied(app: &App) -> ([i64; 2], NewRun) {
    prepare(app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let first = back_up(&app.store, job, &[b"first"]).await;
    let second = back_up(&app.store, job, &[b"both", b"deleted"]).await;
    copy(app).await;
    app.store.delete_snapshot(second).await.unwrap();
    assert_eq!(done(app.store.sweep().await.unwrap()), (2, 1));
    copy(app).await;
    ([first, second], job)
}

/// The database that knew the number of the deleted backup is lost, and the server makes a new
/// backup before it looks at the copy. `copied` reads all files of the copy but the marker.
async fn a_deleted_backup_stays_readable(
    test: &str,
    (folders, app): (Folders, Arc<App>),
    target: Value,
    copied: impl Fn() -> BTreeMap<String, Vec<u8>>,
) {
    let ([first, second], job) = deleted_but_copied(&app).await;
    let before = copied();
    let app = without_its_database(&folders, app, target).await;
    let new = back_up(&app.store, job, &[b"both", b"new"]).await;
    assert!(new > second, "{new} after {second}");
    prepare(&app).await.unwrap();
    let status = copy(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 3));
    let after = copied();
    for (path, bytes) in &before {
        assert!(after.get(path) == Some(bytes), "{path}");
    }

    let fresh = rebuilt(test, after, &app.store.recovery_key(), 3).await;
    let restored = self::app(&fresh).await;
    // In the order they were made, which is what the retention goes by.
    assert_eq!(left(&restored).await, [first, second, new]);
    let mut started = i64::MIN;
    for (id, contents) in [
        (first, vec![&b"first"[..]]),
        (second, vec![b"both", b"deleted"]),
        (new, vec![b"both", b"new"]),
    ] {
        assert_eq!(read_back(&restored.store, id).await, contents);
        // Names, times and rights as well.
        let entries = restored.store.page(id, 0).await.unwrap().unwrap();
        assert_eq!(entries[3], file("/home/me/00000.txt", &contents[..1]));
        let run = restored.jobs.run(id).await.unwrap();
        assert!(run.started_at >= started);
        started = run.started_at;
    }

    // It goes when its days are over.
    days_later(&app).await;
    assert_eq!(look(&app).await.snapshots, 2);
    let there: BTreeSet<String> = copied().into_keys().collect();
    assert_eq!(there, own_files(&folders));
}

#[tokio::test]
async fn a_deleted_backup_stays_in_the_folder_when_the_database_is_lost() {
    let test = "copy-number";
    let server = with_folder(test).await;
    let folder = server.0.copy();
    let copied = || without_marker(&folder);
    let target = json!({ "type": "folder" });
    a_deleted_backup_stays_readable("copy-number-new", server, target, copied).await;
}

#[tokio::test]
async fn a_deleted_backup_stays_in_the_bucket_when_the_database_is_lost() {
    let s3 = S3::start().await;
    let folders = Folders::new("copy-number-s3");
    let app = app(&folders).await;
    app.copy.save(settings(bucket(&s3), 30)).await.unwrap();
    let copied = || {
        let objects = s3.objects.lock().unwrap();
        let files = objects.iter().filter_map(|(path, bytes)| {
            let path = path.strip_prefix("nas/one/")?;
            (path != MARKER).then(|| (path.to_owned(), bytes.clone()))
        });
        files.collect()
    };
    let server = (folders, app);
    a_deleted_backup_stays_readable("copy-number-s3-new", server, bucket(&s3), copied).await;
}

/// The clock of the server was wrong at its start, so that did not skip the numbers.
#[tokio::test]
async fn no_new_backup_takes_a_number_the_copy_has() {
    let (folders, app) = with_folder("copy-number-clock").await;
    let ([first, second], job) = deleted_but_copied(&app).await;
    let before = without_marker(&folders.copy());
    let app = without_its_database(&folders, app, json!({ "type": "folder" })).await;
    sqlx::query("UPDATE sqlite_sequence SET seq = ? WHERE name = 'runs'")
        .bind(first)
        .execute(&app.store.pool())
        .await
        .unwrap();
    prepare(&app).await.unwrap();
    copy(&app).await;
    let new = back_up(&app.store, job, &[b"new"]).await;
    assert!(new > second, "{new} after {second}");
    assert_eq!(copy(&app).await.error, None);
    let after = without_marker(&folders.copy());
    for (path, bytes) in before {
        assert!(after.get(&path) == Some(&bytes), "{path}");
    }
}

/// The numbers of devices are given anew. What was deleted must not be in the way of the device
/// that has the number now.
#[tokio::test]
async fn a_deleted_backup_of_a_removed_device_does_not_keep_another_one_out() {
    let (folders, app) = with_folder("copy-number-device").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"first"]).await;
    let removed = add_job(&app.store, 2).await;
    let second = back_up(&app.store, removed, &[b"deleted"]).await;
    copy(&app).await;
    app.store.delete_snapshot(second).await.unwrap();
    done(app.store.sweep().await.unwrap());
    let app = without_its_database(&folders, app, json!({ "type": "folder" })).await;
    let other = add_job(&app.store, 3).await;
    assert_eq!(other.device, removed.device);
    let new = back_up(&app.store, other, &[b"new"]).await;
    prepare(&app).await.unwrap();
    assert_eq!(copy(&app).await.error, None);

    let copied = without_marker(&folders.copy());
    let fresh = unpacked("copy-number-device-new", copied, &app.store.recovery_key());
    let rebuilt = Store::rebuild(&fresh.data(), &fresh.config())
        .await
        .unwrap();
    assert_eq!((rebuilt.snapshots, rebuilt.lost), (2, vec![second]));
    let restored = fresh.open().await.unwrap();
    assert_eq!(read_back(&restored, new).await, [b"new"]);
}

#[tokio::test]
async fn an_unknown_place_is_never_filled_by_itself() {
    let (folders, app) = with_folder("copy-place").await;
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"one"]).await;
    assert_eq!(copy(&app).await.error, Some(CopyError::NotPrepared));
    assert!(tree(&folders.copy()).is_empty());
    prepare(&app).await.unwrap();
    prepare(&app).await.unwrap();
    assert_eq!(look(&app).await.error, None, "without being asked again");
    let mine = without_marker(&folders.copy());

    // Another disk is there now.
    let aside = folders.0.join("aside");
    fs::rename(folders.copy(), &aside).unwrap();
    assert_eq!(copy(&app).await.error, Some(CopyError::Unreachable));
    assert!(!folders.copy().exists());
    fs::create_dir(folders.copy()).unwrap();
    assert_eq!(copy(&app).await.error, Some(CopyError::NotPrepared));
    fs::remove_dir(folders.copy()).unwrap();

    // The copy of another server, with and without its marker.
    let (other, stranger) = with_folder("copy-place-other").await;
    prepare(&stranger).await.unwrap();
    let their = add_job(&stranger.store, 1).await;
    back_up(&stranger.store, their, &[b"theirs"]).await;
    copy(&stranger).await;
    fs::rename(other.copy(), folders.copy()).unwrap();
    let theirs = tree(&folders.copy());
    assert_eq!(copy(&app).await.error, Some(CopyError::Foreign));
    assert!(matches!(prepare(&app).await, Err(CopyingError::Foreign)));
    assert_eq!(tree(&folders.copy()), theirs);
    fs::remove_file(folders.copy().join(MARKER)).unwrap();
    assert!(matches!(prepare(&app).await, Err(CopyingError::Foreign)));
    assert!(!folders.copy().join(MARKER).exists());

    // The own one comes back.
    fs::remove_dir_all(folders.copy()).unwrap();
    fs::rename(aside, folders.copy()).unwrap();
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(without_marker(&folders.copy()), mine);
}

#[tokio::test]
async fn what_is_deleted_here_goes_later_there() {
    let (folders, app) = with_folder("copy-delete").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let ids = [
        back_up(&app.store, job, &[b"both", b"only first"]).await,
        back_up(&app.store, job, &[b"both", b"only second"]).await,
        back_up(&app.store, job, &[b"both", b"only third"]).await,
    ];
    copy(&app).await;
    let all = copied_files(&folders);
    for id in &ids[..2] {
        app.store.delete_snapshot(*id).await.unwrap();
    }
    assert_eq!(done(app.store.sweep().await.unwrap()), (2, 2));
    let status = copy(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 3));
    assert_eq!(copied_files(&folders), all);

    // The days of the first are over; the second needs its parts, which only the copy has now.
    sqlx::query("UPDATE copied_manifests SET gone_ms = gone_ms - ? WHERE run_id = ?")
        .bind(31 * DAY)
        .bind(ids[0])
        .execute(&app.store.pool())
        .await
        .unwrap();
    let status = look(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 2));
    let left = copied_files(&folders);
    assert_eq!(all.len() - left.len(), 3, "manifest, list and one chunk");
    assert!(!left.contains(&format!("manifests/{}.manifest", ids[0])));

    // Fewer days hold only after those of before.
    app.copy.save(folder_target(0)).await.unwrap();
    let status = look(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 2));
    assert_eq!(status.lowering.unwrap().days, 30);
    sqlx::query("UPDATE copy_state SET kept_until_ms = 0")
        .execute(&app.store.pool())
        .await
        .unwrap();
    let status = look(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 1));
    assert_eq!(copied_files(&folders), own_files(&folders));
    let contents = read_back(&app.store, ids[2]).await;
    assert_eq!(contents, [&b"both"[..], b"only third"]);
}

/// Deleted here while the copy looks for what nobody needs: its days there have only begun.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_deleted_beside_the_cleaning_stays_in_the_copy() {
    let (folders, app) = with_folder("copy-delete-beside").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let old = back_up(&app.store, job, &[b"old"]).await;
    let beside = back_up(&app.store, job, &[b"beside"]).await;
    copy(&app).await;
    let all = copied_files(&folders);
    app.store.delete_snapshot(old).await.unwrap();
    look(&app).await;
    copy(&app).await;
    days_later(&app).await;

    let mut held = hold_up(&folders.data(), Point::CopyCleans);
    let cleaning = tokio::spawn({
        let app = app.clone();
        async move { look(&app).await.error }
    });
    held.reached().await;
    app.store.delete_snapshot(beside).await.unwrap();
    held.go_on(false);
    assert_eq!(cleaning.await.unwrap(), None);
    let left = copied_files(&folders);
    assert_eq!(
        all.len() - left.len(),
        3,
        "manifest, list and chunk of the old one"
    );
    assert!(left.contains(&format!("manifests/{beside}.manifest")));
}

/// Four backups that only the copy still has; the days of the first are over.
async fn waiting_in_the_copy(app: &App) -> [i64; 4] {
    prepare(app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let mut ids = [0; 4];
    for (id, content) in ids.iter_mut().zip([b"0", b"1", b"2", b"3"]) {
        *id = back_up(&app.store, job, &[content]).await;
    }
    copy(app).await;
    for id in ids {
        app.store.delete_snapshot(id).await.unwrap();
    }
    done(app.store.sweep().await.unwrap());
    assert_eq!(copy(app).await.error, None);
    sqlx::query("UPDATE copied_manifests SET gone_ms = gone_ms - ? WHERE run_id = ?")
        .bind(31 * DAY)
        .bind(ids[0])
        .execute(&app.store.pool())
        .await
        .unwrap();
    ids
}

/// The disk of the copy is away while the round reads there, so its folder is an empty mount point.
/// What waits for its days to pass must not go because of that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_that_drops_out_loses_no_deleted_backup() {
    let (folders, app) = with_folder("copy-drops-out").await;
    waiting_in_the_copy(&app).await;
    let all = copied_files(&folders);
    let mut held = hold_up(&folders.data(), Point::CopyCleans);
    let mut read = hold_up(&folders.data(), Point::CopyRead);
    let mut cleaning = tokio::spawn({
        let app = app.clone();
        async move { copy(&app).await.error }
    });
    held.reached().await;
    // Windows does not let the folder itself be renamed while the server has it open.
    let aside = folders.0.join("aside");
    fs::create_dir(&aside).unwrap();
    let parts = ["manifests", "pages", "chunks", MARKER];
    for part in parts {
        fs::rename(folders.copy().join(part), aside.join(part)).unwrap();
    }
    held.go_on(false);
    let back = || {
        for part in parts {
            fs::rename(aside.join(part), folders.copy().join(part)).unwrap();
        }
    };
    // Back before the marker is looked at again, unless the round has ended by then.
    let error = tokio::select! {
        error = &mut cleaning => {
            back();
            read.go_on(false);
            error.unwrap()
        }
        () = read.reached() => {
            back();
            read.go_on(false);
            cleaning.await.unwrap()
        }
    };
    assert_eq!(copied_files(&folders), all);
    assert_eq!(error, Some(CopyError::Unreachable));

    let status = copy(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 3));
    let gone = all.len() - copied_files(&folders).len();
    assert_eq!(gone, 3, "manifest, list and chunk of the first one");
}

/// So much more time passed between two looks at the copy.
async fn waited(app: &App, ms: i64) {
    sqlx::query("UPDATE copy_missing SET waited_ms = waited_ms + ?")
        .bind(ms)
        .execute(&app.store.pool())
        .await
        .unwrap();
}

/// The manifest of a backup that still waits is missing, seen by the cleaning or by the list of
/// the week. The disk may be back only in part, so nothing goes at first. One that is really lost
/// does not hold the cleaning up for good, and counts as that only a day later: a disk that comes back
/// in part is noticed within one. The time the server was off is no part of it.
#[tokio::test]
async fn a_missing_manifest_counts_as_lost_only_a_day_later() {
    for (test, listed) in [("copy-lost-clean", false), ("copy-lost-list", true)] {
        let (folders, app) = with_folder(test).await;
        let [_, away, lost, _] = waiting_in_the_copy(&app).await;
        let path = |id: i64| folders.copy().join(format!("manifests/{id}.manifest"));
        let (away, away_bytes) = (path(away), fs::read(path(away)).unwrap());
        fs::remove_file(&away).unwrap();
        fs::remove_file(path(lost)).unwrap();
        let all = copied_files(&folders);
        if listed {
            sqlx::query("UPDATE copy_state SET listed_ms = listed_ms - ?")
                .bind(8 * DAY)
                .execute(&app.store.pool())
                .await
                .unwrap();
        }
        assert_eq!(copy(&app).await.error, Some(CopyError::Failed), "{test}");
        assert_eq!(copied_files(&folders), all, "{test}");

        // Another look at once finds it missing too, and still nothing goes.
        assert_eq!(copy(&app).await.error, Some(CopyError::Failed), "{test}");
        assert_eq!(copied_files(&folders), all, "{test}");
        waited(&app, DAY - 10 * 60 * 1000).await;
        close(app).await;
        let app = app_with_copy(&folders, Some(folders.copy())).await;
        assert_eq!(copy(&app).await.error, Some(CopyError::Failed), "{test}");
        assert_eq!(copied_files(&folders), all, "{test}");

        fs::write(&away, away_bytes).unwrap();
        waited(&app, 10 * 60 * 1000).await;
        let status = copy(&app).await;
        assert_eq!((status.error, status.snapshots), (None, 2), "{test}");
        // Three of the first, list and chunk of the lost one; the other one came back.
        let gone = all.len() + 1 - copied_files(&folders).len();
        assert_eq!(gone, 5, "{test}");
        assert_eq!(copy(&app).await.error, None, "{test}");
    }
}

/// Only so many names of files to delete are in memory at once.
#[tokio::test]
async fn a_copy_is_cleaned_in_parts() {
    let (folders, app) = with_folder("copy-delete-parts").await;
    let mut app = Arc::into_inner(app).unwrap();
    app.copy.set_at_once(1);
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let mut ids = Vec::new();
    for content in [b"1", b"2", b"3", b"4"] {
        ids.push(back_up(&app.store, job, &[b"both", content]).await);
    }
    copy(&app).await;
    for id in &ids[..3] {
        app.store.delete_snapshot(*id).await.unwrap();
    }
    assert_eq!(done(app.store.sweep().await.unwrap()), (3, 3));
    copy(&app).await;
    days_later(&app).await;
    let status = look(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 1));
    assert_eq!(copied_files(&folders), own_files(&folders));
    let cleaning: bool = sqlx::query_scalar("SELECT cleaning FROM copy_state")
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    assert!(!cleaning);
}

/// The names of all files are in memory once at most: the sweep gives way to the copy, and neither
/// keeps a backup waiting.
#[tokio::test]
async fn the_sweep_gives_way_to_the_list_of_the_copy() {
    let (_folders, app) = with_folder("copy-memory").await;
    let job = add_job(&app.store, 1).await;
    let first = back_up(&app.store, job, &[b"1"]).await;
    app.store.delete_snapshot(first).await.unwrap();
    let copying = app.store.all_names().await;
    assert_eq!(app.store.sweep().await.unwrap(), Sweep::CopyRunning);
    let limit = std::time::Duration::from_secs(20);
    let backup = back_up(&app.store, job, &[b"2"]);
    let second = tokio::time::timeout(limit, backup).await.unwrap();
    app.clean().await;
    drop(copying);
    assert_eq!(done(app.store.sweep().await.unwrap()), (1, 1));
    assert_eq!(read_back(&app.store, second).await, [b"2"]);
}

/// Whoever may write on the disk of the copy, and nowhere else, must not reach the server's own
/// files through it: the half written chunks there would be the recovery key.
#[tokio::test]
async fn a_link_in_the_copy_does_not_lead_to_the_key() {
    let (folders, app) = with_folder("copy-link-key").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"one"]).await;
    assert_eq!(copy(&app).await.error, None);
    let config = config_files(&folders);
    assert!(!config.is_empty());
    let own = own_files(&folders);
    for folder in [
        "chunks/tmp",
        "pages/tmp",
        "manifests",
        "chunks/00",
        "pages/ff",
    ] {
        let folder = folders.copy().join(folder);
        let aside = folders.0.join("aside");
        fs::rename(&folder, &aside).unwrap();
        link_folder(&folder, &folders.config());
        back_up(
            &app.store,
            job,
            &[b"one", folder.to_str().unwrap().as_bytes()],
        )
        .await;
        let status = copy(&app).await;
        assert_eq!(status.error, Some(CopyError::Failed), "{folder:?}");
        assert_eq!(config_files(&folders), config, "{folder:?}");
        // Neither does the takeover of the place, nor its first preparation.
        fs::rename(folders.copy().join(MARKER), folders.0.join(MARKER)).unwrap();
        assert!(prepare(&app).await.is_err(), "{folder:?}");
        assert_eq!(config_files(&folders), config, "{folder:?}");
        fs::rename(folders.0.join(MARKER), folders.copy().join(MARKER)).unwrap();
        remove_link(&folder);
        fs::rename(aside, &folder).unwrap();
        assert_eq!(copy(&app).await.error, None, "{folder:?}");
    }
    assert!(own.is_subset(&own_files(&folders)));
    assert_eq!(own_files(&folders), copied_files(&folders));
}

/// Cleaning up in the copy would take the chunks of a backup that is not finished.
#[tokio::test]
async fn a_link_in_the_copy_does_not_lead_to_the_store() {
    let (folders, app) = with_folder("copy-link-store").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"one"]).await;
    assert_eq!(copy(&app).await.error, None);
    fs::remove_dir_all(folders.copy().join("chunks")).unwrap();
    link_folder(
        &folders.copy().join("chunks"),
        &folders.data().join("chunks"),
    );
    let run = start(&app.store, job).await;
    put(&app.store, run, b"new file").await.unwrap();
    let mut entries = home();
    entries.push(file("/home/me/new.txt", &[b"new file"]));
    app.store.put_page(run, 0, entries).await.unwrap();
    assert_eq!(copy(&app).await.error, Some(CopyError::Failed));
    let succeeded = end(RunState::Succeeded, 1);
    app.store.finish_run(run, succeeded).await.unwrap();
    assert_eq!(read_back(&app.store, run.run).await, [b"new file"]);
    remove_link(&folders.copy().join("chunks"));
}

/// A damaged chunk is not looked for behind a link either.
#[tokio::test]
async fn healing_does_not_read_through_a_link() {
    let (folders, app) = with_folder("copy-link-heal").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"one"]).await;
    assert_eq!(copy(&app).await.error, None);
    let chunk = folders.files("chunks").remove(0);
    fs::write(&chunk, b"rubbish").unwrap();
    let first = chunk.parent().unwrap().file_name().unwrap();
    let there = folders.copy().join("chunks").join(first);
    let aside = folders.0.join("aside");
    fs::rename(&there, &aside).unwrap();
    link_folder(&there, &aside);
    let repaired = async || {
        app.check.start(0).await.unwrap();
        app.check.round(app.around()).await.unwrap();
        let last = app.check.status(&app.store).await.unwrap().last.unwrap();
        (last.repaired, last.damaged)
    };
    assert_eq!(repaired().await, (0, 1));
    remove_link(&there);
    fs::rename(aside, there).unwrap();
    assert_eq!(repaired().await, (1, 0));
}

/// The folder was not there at the start, and what comes then leads into the server's own.
#[tokio::test]
async fn a_folder_that_comes_later_is_looked_at_as_well() {
    let folders = Folders::new("copy-link-root");
    let app = app_with_copy(&folders, Some(folders.copy())).await;
    app.copy.save(folder_target(30)).await.unwrap();
    assert_eq!(copy(&app).await.error, Some(CopyError::Unreachable));
    fs::create_dir(folders.config().join("inner")).unwrap();
    let config = config_files(&folders);
    for target in [folders.config().join("inner"), folders.config()] {
        link_folder(&folders.copy(), &target);
        assert!(matches!(prepare(&app).await, Err(CopyingError::Place(_))));
        assert_eq!(copy(&app).await.error, Some(CopyError::Failed));
        assert_eq!(config_files(&folders), config);
        remove_link(&folders.copy());
    }
    // One that leads elsewhere is fine: the admin named it.
    fs::create_dir(folders.0.join("disk")).unwrap();
    link_folder(&folders.copy(), &folders.0.join("disk"));
    prepare(&app).await.unwrap();
    assert_eq!(look(&app).await.error, None);
    remove_link(&folders.copy());
}

/// Files of somebody else next to the half written ones stay.
#[tokio::test]
async fn only_half_written_files_of_the_copy_go() {
    let (folders, app) = with_folder("copy-half").await;
    prepare(&app).await.unwrap();
    assert_eq!(copy(&app).await.error, None);
    let half = "chunks/tmp/0123456789abcdef0123456789abcdef";
    let theirs = ["chunks/tmp/notes.txt", "manifests/notes.new"];
    for path in [half].into_iter().chain(theirs) {
        fs::write(folders.copy().join(path), b"x").unwrap();
    }
    fs::create_dir(
        folders
            .copy()
            .join("pages/tmp/fedcba9876543210fedcba9876543210"),
    )
    .unwrap();
    assert_eq!(copy(&app).await.error, None);
    let left = copied_files(&folders);
    assert_eq!(left, theirs.map(str::to_owned).into());
}

/// Each would delete there what only the other one knows.
#[tokio::test]
async fn only_one_of_two_servers_with_the_same_key_makes_the_copy() {
    let (folders, old) = with_folder("copy-twins").await;
    prepare(&old).await.unwrap();
    let job = add_job(&old.store, 1).await;
    let shared = back_up(&old.store, job, &[b"both", b"shared"]).await;
    assert_eq!(copy(&old).await.error, None);
    let key = old.store.recovery_key();
    let fresh = rebuilt("copy-twins-new", tree(&folders.copy()), key.as_str(), 1).await;
    let new = app_with_copy(&fresh, Some(folders.copy())).await;
    new.copy.save(folder_target(30)).await.unwrap();

    // Both go on with a backup of their own.
    let only_old = back_up(&old.store, job, &[b"both", b"only old"]).await;
    let only_new = back_up(&new.store, job, &[b"both", b"only new"]).await;
    assert_ne!(only_old, only_new);
    assert_eq!(copy(&old).await.error, None);
    let half = folders.copy().join("chunks/tmp").join("5".repeat(32));
    fs::write(&half, b"x").unwrap();
    let before = tree(&folders.copy());
    for _ in 0..2 {
        assert_eq!(copy(&new).await.error, Some(CopyError::Foreign));
        assert_eq!(tree(&folders.copy()), before, "nothing there or away");
    }
    fs::remove_file(half).unwrap();
    assert_eq!(copy(&old).await.error, None, "the old one goes on");

    prepare(&new).await.unwrap();
    let status = look(&new).await;
    // The one of the old server stays as well.
    assert_eq!((status.error, status.snapshots), (None, 3));
    assert!(status.complete_at.is_some());
    let manifest = format!("manifests/{only_new}.manifest");
    let there = tree(&folders.copy());
    let olds = format!("manifests/{only_old}.manifest");
    assert_eq!(there[&olds], before[&olds]);
    assert_eq!(
        there[&manifest],
        tree(&fresh.data().join("manifests"))[&format!("{only_new}.manifest")]
    );
    assert!(own_files(&fresh).is_subset(&copied_files(&folders)));

    // The old one has something to copy and something to delete, and does neither.
    back_up(&old.store, job, &[b"later"]).await;
    old.store.delete_snapshot(shared).await.unwrap();
    done(old.store.sweep().await.unwrap());
    old.copy.save(folder_target(0)).await.unwrap();
    assert_eq!(copy(&old).await.error, Some(CopyError::Foreign));
    assert_eq!(tree(&folders.copy()), there);

    // Back again: what only the new one knew stays for the days, then it goes.
    old.copy.save(folder_target(30)).await.unwrap();
    let third = back_up(&new.store, job, &[b"third"]).await;
    let fourth = back_up(&new.store, job, &[b"fourth"]).await;
    assert_eq!(copy(&new).await.error, None);
    prepare(&old).await.unwrap();
    assert_eq!(look(&old).await.error, None);
    assert_eq!(copy(&new).await.error, Some(CopyError::Foreign));
    assert!(own_files(&folders).is_subset(&copied_files(&folders)));
    let gone = format!("manifests/{fourth}.manifest");
    assert!(third < fourth && copied_files(&folders).contains(&gone));
    days_later(&old).await;
    assert_eq!(look(&old).await.error, None);
    assert_eq!(copied_files(&folders), own_files(&folders));
}

/// A marker that names no server belongs to none, also not to one that never prepared a copy.
#[tokio::test]
async fn a_cloned_server_leaves_the_copy_alone_until_it_is_taken_over() {
    let (folders, app) = with_folder("copy-clone").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"both"]).await;
    assert_eq!(copy(&app).await.error, None);
    close(app).await;
    let second = cloned("copy-clone-second", &folders);
    let one = app_with_copy(&folders, Some(folders.copy())).await;
    let two = app_with_copy(&second, Some(folders.copy())).await;

    back_up(&one.store, job, &[b"both", b"of one"]).await;
    assert_eq!(copy(&one).await.error, None);
    let there = tree(&folders.copy());
    back_up(&two.store, job, &[b"both", b"of two"]).await;
    for _ in 0..2 {
        assert_eq!(copy(&two).await.error, Some(CopyError::Foreign));
        assert_eq!(tree(&folders.copy()), there);
    }
    assert_eq!(copy(&one).await.error, None, "the first one goes on");

    prepare(&two).await.unwrap();
    assert_eq!(look(&two).await.error, None);
    assert!(own_files(&second).is_subset(&copied_files(&folders)));
    let there = tree(&folders.copy());
    assert_eq!(copy(&one).await.error, Some(CopyError::Foreign));
    assert_eq!(tree(&folders.copy()), there);
}

#[tokio::test]
async fn a_cloned_server_leaves_the_bucket_alone_until_it_is_taken_over() {
    let folders = Folders::new("copy-s3-clone");
    let s3 = S3::start().await;
    let first = app(&folders).await;
    first.copy.save(settings(bucket(&s3), 0)).await.unwrap();
    prepare(&first).await.unwrap();
    let job = add_job(&first.store, 1).await;
    let backup = back_up(&first.store, job, &[b"both"]).await;
    assert_eq!(copy(&first).await.error, None);
    close(first).await;
    let second = cloned("copy-s3-clone-second", &folders);
    let (one, two) = (app(&folders).await, app(&second).await);
    let there = || s3.objects.lock().unwrap().clone();

    assert_eq!(copy(&two).await.error, None, "whoever is first has it");
    let before = there();
    one.store.delete_snapshot(backup).await.unwrap();
    done(one.store.sweep().await.unwrap());
    assert_eq!(copy(&one).await.error, Some(CopyError::Foreign));
    assert_eq!(there(), before);
    prepare(&one).await.unwrap();
    assert_eq!(look(&one).await.error, None);
    let before = there();
    assert_eq!(copy(&two).await.error, Some(CopyError::Foreign));
    assert_eq!(there(), before);
}

/// Both find their own number when they begin at the same moment; the later one has the copy.
#[tokio::test]
async fn a_clone_that_begins_at_the_same_time_is_found_out() {
    const OBJECT: &str = "nas/one/hangar-backup-copy.json";
    let folders = Folders::new("copy-s3-same-time");
    let s3 = S3::start().await;
    let app = app(&folders).await;
    app.copy.save(settings(bucket(&s3), 0)).await.unwrap();
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    back_up(&app.store, job, &[b"one"]).await;
    let old = s3.objects.lock().unwrap()[OBJECT].clone();
    let mut theirs: Value = serde_json::from_slice(&old).unwrap();
    theirs["round_id"] = "f".repeat(32).into();
    // Looked at right after the own number went there, before the first chunk.
    let then = (OBJECT.to_owned(), theirs.to_string().into_bytes());
    *s3.after.lock().unwrap() = Some(((Method::PUT, OBJECT), then));
    s3.log.lock().unwrap().clear();
    assert_eq!(copy(&app).await.error, Some(CopyError::Foreign));
    let round = (Method::PUT, OBJECT.to_owned());
    assert_eq!(*s3.log.lock().unwrap(), [round], "nothing but the number");
}

/// The database does not get to know that the new number is there.
async fn crash_after_the_marker(app: &App) {
    let pool = app.store.pool();
    sqlx::query(
        "CREATE TRIGGER crash BEFORE UPDATE ON copy_rounds WHEN NEW.next_id IS NULL
         BEGIN SELECT RAISE(ABORT, 'crash'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(copy(app).await.error, Some(CopyError::Failed));
    sqlx::query("DROP TRIGGER crash")
        .execute(&pool)
        .await
        .unwrap();
}

async fn numbers(app: &App) -> (String, Option<String>) {
    sqlx::query_as("SELECT round_id, next_id FROM copy_rounds")
        .fetch_one(&app.store.pool())
        .await
        .unwrap()
}

fn number_in(marker: &[u8]) -> String {
    let marker: Value = serde_json::from_slice(marker).unwrap();
    marker["round_id"].as_str().unwrap().to_owned()
}

/// Whether the marker or the database comes first when everything ends in between.
#[tokio::test]
async fn a_crash_between_marker_and_database_locks_nobody_out() {
    let (folders, app) = with_folder("copy-crash").await;
    prepare(&app).await.unwrap();
    assert_eq!(copy(&app).await.error, None);
    let marker = || number_in(&fs::read(folders.copy().join(MARKER)).unwrap());
    let before = marker();
    // The new number is noted, but the marker cannot be written.
    let in_the_way = folders.copy().join(format!("{MARKER}.new"));
    fs::create_dir(&in_the_way).unwrap();
    assert!(copy(&app).await.error.is_some());
    let (round, next) = numbers(&app).await;
    assert_eq!((round, marker()), (before.clone(), before));
    assert!(next.is_some());
    fs::remove_dir(in_the_way).unwrap();
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(numbers(&app).await, (marker(), None));

    crash_after_the_marker(&app).await;
    assert_eq!(numbers(&app).await.1, Some(marker()));
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(numbers(&app).await, (marker(), None));
}

#[tokio::test]
async fn a_crash_between_bucket_and_database_locks_nobody_out() {
    let folders = Folders::new("copy-s3-crash");
    let s3 = S3::start().await;
    let app = app(&folders).await;
    app.copy.save(settings(bucket(&s3), 30)).await.unwrap();
    prepare(&app).await.unwrap();
    assert_eq!(copy(&app).await.error, None);
    let object = format!("nas/one/{MARKER}");
    let marker = || number_in(&s3.objects.lock().unwrap()[&object]);
    let before = marker();
    *s3.refused.lock().unwrap() = Some((Method::PUT, object.clone()));
    assert_eq!(copy(&app).await.error, Some(CopyError::Refused));
    let (round, next) = numbers(&app).await;
    assert_eq!((round, marker()), (before.clone(), before));
    assert!(next.is_some());
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(numbers(&app).await, (marker(), None));

    crash_after_the_marker(&app).await;
    assert_eq!(numbers(&app).await.1, Some(marker()));
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(numbers(&app).await, (marker(), None));
}

/// Two disks in turn, one of them always in another house.
#[tokio::test]
async fn disks_can_be_changed_in_turn() {
    let (folders, app) = with_folder("copy-turns").await;
    let job = add_job(&app.store, 1).await;
    let aside = folders.0.join("aside");
    prepare(&app).await.unwrap();
    assert_eq!(copy(&app).await.error, None);
    fs::rename(folders.copy(), &aside).unwrap();
    fs::create_dir(folders.copy()).unwrap();
    prepare(&app).await.unwrap();
    for turn in 0..4_u8 {
        back_up(&app.store, job, &[&[turn]]).await;
        assert_eq!(copy(&app).await.error, None, "{turn}");
        assert_eq!(copied_files(&folders), own_files(&folders));
        let third = folders.0.join("third");
        fs::rename(folders.copy(), &third).unwrap();
        fs::rename(&aside, folders.copy()).unwrap();
        fs::rename(&third, &aside).unwrap();
    }
}

#[tokio::test]
async fn a_marker_without_a_server_is_taken_over_only_when_asked() {
    let (folders, app) = with_folder("copy-nameless").await;
    prepare(&app).await.unwrap();
    let path = folders.copy().join(MARKER);
    let mut marker: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    marker.as_object_mut().unwrap().remove("server_id").unwrap();
    let nameless = marker.to_string();
    fs::write(&path, &nameless).unwrap();
    for forget in [false, true] {
        if forget {
            sqlx::query("UPDATE copy_state SET server_id = NULL")
                .execute(&app.store.pool())
                .await
                .unwrap();
        }
        assert_eq!(copy(&app).await.error, Some(CopyError::Foreign));
        assert_eq!(fs::read_to_string(&path).unwrap(), nameless);
    }
    prepare(&app).await.unwrap();
    assert_eq!(look(&app).await.error, None);
}

#[tokio::test]
async fn a_server_stops_when_its_bucket_is_taken_over() {
    const OBJECT: &str = "nas/one/hangar-backup-copy.json";
    let folders = Folders::new("copy-s3-twins");
    let s3 = S3::start().await;
    let old = app(&folders).await;
    old.copy.save(settings(bucket(&s3), 0)).await.unwrap();
    let job = add_job(&old.store, 1).await;
    let first = back_up(&old.store, job, &[b"one", b"only first"]).await;
    prepare(&old).await.unwrap();
    assert_eq!(copy(&old).await.error, None);
    let files = own_files(&folders).into_iter().map(|path| {
        let bytes = fs::read(folders.data().join(&path)).unwrap();
        (path, bytes)
    });
    let key = old.store.recovery_key();
    let fresh = rebuilt("copy-s3-twins-new", files.collect(), key.as_str(), 1).await;
    let new = app(&fresh).await;
    new.copy.save(settings(bucket(&s3), 30)).await.unwrap();
    let writes = || std::mem::take(&mut *s3.log.lock().unwrap());
    let marker = || s3.objects.lock().unwrap()[OBJECT].clone();
    let olds = marker();
    writes();
    assert_eq!(copy(&new).await.error, Some(CopyError::Foreign));
    assert!(writes().is_empty());
    prepare(&new).await.unwrap();
    assert_eq!(look(&new).await.error, None);
    let news = marker();
    assert_ne!(olds, news);
    writes();
    let second = back_up(&old.store, job, &[b"one", b"only second"]).await;
    assert_eq!(copy(&old).await.error, Some(CopyError::Foreign));
    assert!(writes().is_empty());

    // Taken over while it copies: the manifest does not follow.
    let meanwhile = |method, below, bytes: &[u8]| {
        let then = ((method, below), (OBJECT.to_owned(), bytes.to_vec()));
        *s3.meanwhile.lock().unwrap() = Some(then);
    };
    prepare(&old).await.unwrap();
    writes();
    meanwhile(Method::PUT, "nas/one/chunks/", &news);
    assert_eq!(look(&old).await.error, Some(CopyError::Foreign));
    let mut done_before = writes();
    done_before.retain(|(_, path)| path != OBJECT);
    assert!(!done_before.is_empty());
    let manifests =
        |log: &[(Method, String)]| log.iter().any(|(_, path)| path.contains("/manifests/"));
    assert!(!manifests(&done_before), "{done_before:?}");
    let below_second = format!("nas/one/manifests/{second}.manifest");
    assert!(!s3.objects.lock().unwrap().contains_key(&below_second));

    // Taken over while it deletes: the parts stay.
    prepare(&old).await.unwrap();
    assert_eq!(copy(&old).await.error, None);
    old.store.delete_snapshot(first).await.unwrap();
    done(old.store.sweep().await.unwrap());
    writes();
    meanwhile(Method::DELETE, "nas/one/manifests/", &news);
    assert_eq!(copy(&old).await.error, Some(CopyError::Foreign));
    let manifest = format!("nas/one/manifests/{first}.manifest");
    let round = (Method::PUT, OBJECT.to_owned());
    assert_eq!(writes(), [round, (Method::DELETE, manifest)]);

    // The one that has it now makes it whole again.
    prepare(&new).await.unwrap();
    sqlx::query("UPDATE copy_state SET listed_ms = 0")
        .execute(&new.store.pool())
        .await
        .unwrap();
    assert_eq!(copy(&new).await.error, None);
    let objects = s3.objects.lock().unwrap();
    for path in own_files(&fresh) {
        let there = &objects[&format!("nas/one/{path}")];
        assert_eq!(there, &fs::read(fresh.data().join(path)).unwrap());
    }
}

/// Somebody deletes files in the copy: once a week it is looked through.
#[tokio::test]
async fn what_is_lost_in_the_copy_comes_again() {
    let (folders, app) = with_folder("copy-lost").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let first = back_up(&app.store, job, &[b"one"]).await;
    back_up(&app.store, job, &[b"two"]).await;
    copy(&app).await;
    let all = without_marker(&folders.copy());
    for part in ["chunks/", "manifests/"] {
        let path = all.keys().find(|path| path.starts_with(part)).unwrap();
        fs::remove_file(folders.copy().join(path)).unwrap();
    }
    // One left over from a crash, and one that no backup names.
    let half = folders.copy().join("chunks/tmp").join("5".repeat(32));
    fs::write(half, b"x").unwrap();
    let stray = format!("chunks/ab/{}", "ab".repeat(32));
    fs::write(folders.copy().join(stray), b"x").unwrap();
    sqlx::query("UPDATE copy_state SET listed_ms = listed_ms - ?")
        .bind(8 * DAY)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let status = copy(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 2));
    assert_eq!(without_marker(&folders.copy()), all);

    // The mark is in the manifest, which goes there again.
    app.store.keep_snapshot(first, "tax").await.unwrap();
    look(&app).await;
    let manifest = format!("manifests/{first}.manifest");
    let copied = fs::read(folders.copy().join(&manifest)).unwrap();
    assert_ne!(copied, all[&manifest]);
    assert_eq!(copied, fs::read(folders.data().join(manifest)).unwrap());
}

/// A damaged chunk does not reach the copy, and its backup does not count as copied. The others do.
#[tokio::test]
async fn what_is_damaged_here_is_not_copied() {
    let (folders, app) = with_folder("copy-damaged").await;
    prepare(&app).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let bad = back_up(&app.store, job, &[b"one"]).await;
    let chunk = folders.files("chunks").remove(0);
    fs::write(&chunk, b"rubbish").unwrap();
    let good = back_up(&app.store, job, &[b"two"]).await;
    let status = copy(&app).await;
    let expected = (Some(CopyError::Failed), 1);
    assert_eq!((status.error, status.snapshots), expected);
    assert!(status.complete_at.is_none());
    let copied = tree(&folders.copy());
    assert!(copied.contains_key(&format!("manifests/{good}.manifest")));
    assert!(!copied.contains_key(&format!("manifests/{bad}.manifest")));
    let name = chunk.file_name().unwrap().to_str().unwrap();
    assert!(!copied.keys().any(|path| path.ends_with(name)));
    app.store.delete_snapshot(bad).await.unwrap();
    assert_eq!(copy(&app).await.error, None);
}

#[tokio::test]
async fn a_bucket_gets_the_same_in_the_right_order() {
    let folders = Folders::new("copy-s3");
    let s3 = S3::start().await;
    let app = app(&folders).await;
    app.copy.save(settings(bucket(&s3), 0)).await.unwrap();
    let job = add_job(&app.store, 1).await;
    let four: [&[u8]; 4] = [b"one", b"two", b"three", b"four"];
    let first = back_up(&app.store, job, &four).await;
    let second = back_up(&app.store, job, &[b"one", b"five"]).await;
    assert_eq!(copy(&app).await.error, Some(CopyError::NotPrepared));
    for path in ["other", "nas/onerous"] {
        let mut objects = s3.objects.lock().unwrap();
        objects.insert(path.to_owned(), b"theirs".to_vec());
    }
    prepare(&app).await.unwrap();
    // Busy for a moment.
    let busy = [(503, "SlowDown"), (500, "InternalError")];
    s3.errors.lock().unwrap().extend(busy);
    let status = copy(&app).await;
    assert_eq!((status.error, status.snapshots), (None, 2));

    let below = || -> BTreeSet<String> {
        let objects = s3.objects.lock().unwrap();
        let paths = objects.keys();
        paths
            .filter_map(|path| path.strip_prefix("nas/one/"))
            .filter(|path| *path != MARKER)
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(below(), own_files(&folders));
    for path in below() {
        let there = s3.objects.lock().unwrap()[&format!("nas/one/{path}")].clone();
        assert_eq!(there, fs::read(folders.data().join(path)).unwrap());
    }
    let log = std::mem::take(&mut *s3.log.lock().unwrap());
    assert!(log.iter().all(|(method, _)| method == Method::PUT));
    let order: Vec<_> = log
        .iter()
        .filter_map(|(_, path)| path.strip_prefix("nas/one/")?.split_once('/'))
        .map(|(part, _)| part)
        .collect();
    assert_eq!(order.len(), below().len(), "nothing twice");
    let mut steps = order;
    steps.dedup();
    let one = ["chunks", "pages", "manifests"];
    assert_eq!(steps, [one, one].concat());

    app.store.delete_snapshot(first).await.unwrap();
    done(app.store.sweep().await.unwrap());
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(below(), own_files(&folders));
    let log = std::mem::take(&mut *s3.log.lock().unwrap());
    let manifest = format!("nas/one/manifests/{first}.manifest");
    let marker = format!("nas/one/{MARKER}");
    let round = (Method::PUT, marker);
    assert_eq!(log[..2], [round.clone(), (Method::DELETE, manifest)]);
    assert!(s3.objects.lock().unwrap().contains_key("nas/onerous"));

    // The whole list, page by page, finds nothing to do.
    sqlx::query("UPDATE copy_state SET listed_ms = 0")
        .execute(&app.store.pool())
        .await
        .unwrap();
    assert_eq!(copy(&app).await.error, None);
    assert_eq!(*s3.log.lock().unwrap(), [round]);
    let contents = read_back(&app.store, second).await;
    assert_eq!(contents, [&b"one"[..], b"five"]);
}

/// Looking whether a bucket is empty ends with the first file of a copy, however long its list is.
#[tokio::test]
async fn a_full_bucket_is_known_after_its_first_page() {
    let folders = Folders::new("copy-s3-full");
    let s3 = S3::start().await;
    let app = app(&folders).await;
    app.copy.save(settings(bucket(&s3), 30)).await.unwrap();
    for n in 0..100 {
        let path = format!("nas/one/chunks/ab/{}{n:02}", "ab".repeat(31));
        s3.objects.lock().unwrap().insert(path, Vec::new());
    }
    assert!(matches!(prepare(&app).await, Err(CopyingError::Foreign)));
    assert_eq!(s3.lists.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_bucket_says_what_is_wrong() {
    let folders = Folders::new("copy-s3-errors");
    let s3 = S3::start().await;
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    app.copy.save(settings(bucket(&s3), 30)).await.unwrap();
    prepare(&app).await.unwrap();
    back_up(&app.store, job, &[b"one"]).await;
    for (error, kind) in [
        ((403, "AccessDenied"), CopyError::Refused),
        ((301, "PermanentRedirect"), CopyError::Refused),
        ((404, "NoSuchBucket"), CopyError::Refused),
        ((403, "QuotaExceeded"), CopyError::Full),
        ((507, "XMinioStorageFull"), CopyError::Full),
        ((400, "InvalidRequest"), CopyError::Failed),
    ] {
        s3.errors.lock().unwrap().push(error);
        assert_eq!(copy(&app).await.error, Some(kind), "{error:?}");
        assert!(s3.errors.lock().unwrap().is_empty());
    }
    for (name, value, kind) in [
        ("secret_key", "wrong", CopyError::Refused),
        ("bucket", "another", CopyError::Refused),
        ("endpoint", "http://127.0.0.1:1", CopyError::Unreachable),
    ] {
        let mut target = bucket(&s3);
        target[name] = value.into();
        app.copy.save(settings(target, 30)).await.unwrap();
        assert_eq!(copy(&app).await.error, Some(kind), "{name}");
    }
    app.copy.save(settings(bucket(&s3), 30)).await.unwrap();
    assert_eq!(copy(&app).await.error, None);
}

#[tokio::test]
async fn the_key_of_the_bucket_stays_on_the_server() {
    let server = Server::start("copy-secret").await;
    let cookie = server.set_up().await;
    let web = async |method, path, body| server.web(method, path, &cookie, body).await;
    let body = |target: Value| json!({ "target": target, "keep_deleted_days": 30 });
    let answer = web("GET", "/copy", Value::Null).await;
    let nothing = json!({
        "settings": { "target": null, "keep_deleted_days": 30 }, "folder_available": false,
        "running": null, "complete_at": null, "snapshots": 0, "error": null, "looking": false,
        "lowering": null
    });
    assert_eq!(answer.body, nothing);
    for path in ["/copy/start", "/copy/prepare"] {
        let answer = web("POST", path, Value::Null).await;
        assert_eq!((answer.status, answer.code()), (422, "copy_target"));
    }
    // Only the environment names a folder.
    let answer = web("PUT", "/copy", body(json!({ "type": "folder" }))).await;
    assert_eq!((answer.status, answer.code()), (422, "copy_target"));

    let job = add_job(&server.app.store, 1).await;
    back_up(&server.app.store, job, &[b"one"]).await;
    let s3 = S3::start().await;
    let mut target = bucket(&s3);
    let mut first = body(target.clone());
    first["password"] = json!(common::PASSWORD);
    let answer = web("PUT", "/copy", first).await;
    assert_eq!(answer.status, 204);
    let shown = web("GET", "/copy", Value::Null).await;
    assert!(!shown.text.contains(S3_SECRET), "{}", shown.text);
    target["secret_key"] = "********".into();
    assert_eq!(shown.body["settings"]["target"], target);
    let answer = web("PUT", "/copy", body(target.clone())).await;
    assert_eq!(answer.status, 204);
    let answer = web("POST", "/copy/prepare", Value::Null).await;
    assert_eq!(answer.status, 204, "the secret is still the right one");
    // The running server does the rest by itself.
    let mut shown = web("GET", "/copy", Value::Null).await;
    for _ in 0..200 {
        if !shown.body["complete_at"].is_null() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        shown = web("GET", "/copy", Value::Null).await;
    }
    assert_eq!(shown.body["snapshots"], 1, "{}", shown.text);
    let elsewhere = S3::start().await;
    target["endpoint"] = format!("http://{}", elsewhere.address).into();
    let answer = web("PUT", "/copy", body(target)).await;
    assert_eq!((answer.status, answer.code()), (422, "copy_target"));

    let answer = server.web("GET", "/copy", "", Value::Null).await;
    assert_eq!(answer.status, 401);
    server.stop().await;
    let data = common::folder_of("copy-secret").join("data");
    let database = fs::read(data.join(DATABASE)).unwrap();
    let secret = S3_SECRET.as_bytes();
    assert!(!database.windows(secret.len()).any(|part| part == secret));
}
