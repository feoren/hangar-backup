//! What happens in the moments between two steps of a sweep or of the end of a run, one after the
//! other instead of by chance. The store is held up by `store::faults`.

use std::sync::Arc;

use hangar_backup_protocol::{ChunkId, RunState};
use hangar_backup_server::store::faults::{hold_up, Point};
use hangar_backup_server::store::{RunOf, Store, StoreError, Stored};

mod common;
use common::backups::*;

/// A run with everything a backup needs but its end.
async fn before_its_end(store: &Store, token: u8) -> RunOf {
    let job = add_job(store, token).await;
    let run = start(store, job).await;
    put(store, run, b"content").await.unwrap();
    let list = [home(), vec![file("/home/me/a", &[b"content"])]].concat();
    store.put_page(run, 0, list).await.unwrap();
    run
}

async fn backups(store: &Store) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1 ORDER BY id")
        .fetch_all(&store.pool())
        .await
        .unwrap()
}

/// Its manifest is written, the database fails.
async fn fail_to_end(folders: &Folders, store: &Arc<Store>, run: RunOf) -> Vec<u8> {
    let mut held = hold_up(&folders.data(), Point::Written);
    let ending = tokio::spawn({
        let store = store.clone();
        async move { store.finish_run(run, end(RunState::Succeeded, 1)).await }
    });
    held.reached().await;
    let written = std::fs::read(manifest(folders, run)).unwrap();
    held.go_on(true);
    ending.await.unwrap().unwrap_err();
    written
}

fn manifest(folders: &Folders, run: RunOf) -> std::path::PathBuf {
    let name = format!("{}.manifest", run.run);
    folders.data().join("manifests").join(name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_whose_end_failed_can_end_again_and_leaves_no_manifest() {
    let folders = Folders::new("window-again");
    let store = Arc::new(folders.open().await.unwrap());
    let run = before_its_end(&store, 1).await;
    fail_to_end(&folders, &store, run).await;
    assert!(!manifest(&folders, run).exists());
    assert!(backups(&store).await.is_empty());
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    store.sweep().await.unwrap();
    assert_eq!(read_back(&store, run.run).await, [b"content"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_does_not_come_back_with_a_run_that_did_not_end() {
    let folders = Folders::new("window-device");
    let store = Arc::new(folders.open().await.unwrap());
    let run = before_its_end(&store, 1).await;
    fail_to_end(&folders, &store, run).await;
    sqlx::query("DELETE FROM devices")
        .execute(&store.pool())
        .await
        .unwrap();
    store.sweep().await.unwrap();
    let devices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM devices")
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!((devices, backups(&store).await), (0, vec![]));
}

/// Whoever has the key of a device decides when a connection breaks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_ends_also_when_its_device_hangs_up() {
    let folders = Folders::new("window-hang-up");
    let store = Arc::new(folders.open().await.unwrap());
    let run = before_its_end(&store, 1).await;
    let mut held = hold_up(&folders.data(), Point::Written);
    tokio::select! {
        ended = store.finish_run(run, end(RunState::Succeeded, 1)) => panic!("{ended:?}"),
        () = held.reached() => {}
    }
    held.go_on(false);
    for _ in 0..200 {
        if backups(&store).await == [run.run] {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the run did not end");
}

/// The end of a run failed, and its manifest is taken back between the look into the folder and
/// the reading: nothing is damaged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_manifest_that_is_taken_back_beside_a_sweep_is_not_damaged() {
    let folders = Folders::new("window-taken-back");
    let store = Arc::new(folders.open().await.unwrap());
    let run = before_its_end(&store, 1).await;
    let written = fail_to_end(&folders, &store, run).await;
    store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    std::fs::write(manifest(&folders, run), written).unwrap();
    let mut held = hold_up(&folders.data(), Point::Listed);
    let sweep = tokio::spawn({
        let store = store.clone();
        async move { store.sweep().await }
    });
    held.reached().await;
    std::fs::remove_file(manifest(&folders, run)).unwrap();
    held.go_on(false);
    sweep.await.unwrap().unwrap();
    assert!(backups(&store).await.is_empty());
    // One that is there and says nothing still is.
    std::fs::write(folders.data().join("manifests/900.manifest"), b"rubbish").unwrap();
    let damaged = store.sweep().await;
    assert!(matches!(damaged, Err(StoreError::ManifestDamaged(900))));
}

/// The disk of the store is away while a sweep looks for backups that only a manifest knows. An
/// empty mount point must not pass for a store without any.
#[tokio::test]
async fn a_store_whose_disk_is_away_is_not_swept() {
    let folders = Folders::new("window-away");
    let store = folders.open().await.unwrap();
    let run = before_its_end(&store, 1).await;
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    let (place, aside) = (folders.data().join("manifests"), folders.0.join("aside"));
    // As in an older copy of the database.
    for change in ["DELETE FROM devices", "DELETE FROM gone_snapshots"] {
        sqlx::query(change).execute(&store.pool()).await.unwrap();
    }
    std::fs::rename(&place, &aside).unwrap();
    let swept = store.sweep().await;
    std::fs::rename(&aside, &place).unwrap();
    assert!(swept.is_err(), "{swept:?}");
    store.sweep().await.unwrap();
    assert_eq!(read_back(&store, run.run).await, [b"content"]);
}

/// Nor does what cannot be seen count as nothing: the limit of the device would hold no more.
#[tokio::test]
async fn a_store_whose_disk_is_away_is_not_measured() {
    let folders = Folders::new("window-away-measured");
    let store = folders.open().await.unwrap();
    let run = before_its_end(&store, 1).await;
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    for part in ["chunks", "pages"] {
        let (place, aside) = (folders.data().join(part), folders.0.join(part));
        std::fs::rename(&place, &aside).unwrap();
        let of = store.unmeasured().await.unwrap().remove(0);
        let measured = store.measure_device(&of, 0, || false).await;
        std::fs::rename(&aside, &place).unwrap();
        assert!(measured.is_err(), "{part}: {measured:?}");
    }
    assert_eq!(store.unmeasured().await.unwrap().len(), 1);
}

/// The manifest is there because the server itself ended at that moment. While the sweep looks,
/// somebody cancels the run: the backup comes back, and what it names must still be there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_is_cancelled_beside_a_sweep_is_gone_or_whole() {
    let folders = Folders::new("window-cancelled");
    let store = Arc::new(folders.open().await.unwrap());
    let run = before_its_end(&store, 1).await;
    let written = fail_to_end(&folders, &store, run).await;
    std::fs::write(manifest(&folders, run), written).unwrap();

    let mut held = hold_up(&folders.data(), Point::Adopted);
    let sweep = tokio::spawn({
        let store = store.clone();
        async move { store.sweep().await }
    });
    held.reached().await;
    store.cancel_run(run.run).await.unwrap();
    store
        .finish_run(run, end(RunState::Cancelled, 0))
        .await
        .unwrap();
    held.go_on(false);
    sweep.await.unwrap().unwrap();
    store.sweep().await.unwrap();
    for backup in backups(&store).await {
        assert_eq!(read_back(&store, backup).await, [b"content"]);
    }
}

/// A device is still noted as the sender of a chunk that no backup of it needs, only one of another
/// device. Returns its next run, and the sweep that comes and goes before `ask` holds the chunk.
async fn forgotten_beside<T: Send + 'static>(
    folders: &Folders,
    ask: impl AsyncFnOnce(Arc<Store>, RunOf) -> T,
) -> (Arc<Store>, RunOf, T) {
    let store = Arc::new(folders.open().await.unwrap());
    let other = before_its_end(&store, 2).await;
    store
        .finish_run(other, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    let job = add_job(&store, 1).await;
    let failed = start(&store, job).await;
    put(&store, failed, b"content").await.unwrap();
    store
        .finish_run(failed, end(RunState::Failed, 0))
        .await
        .unwrap();
    let run = start(&store, job).await;
    let mut held = hold_up(&folders.data(), Point::Asked);
    let sweep = async {
        held.reached().await;
        store.sweep().await.unwrap();
        held.go_on(false);
    };
    let (answer, ()) = tokio::join!(ask(store.clone(), run), sweep);
    (store, run, answer)
}

/// The run ends as a whole backup with the chunk in it.
async fn is_whole(store: &Store, run: RunOf) {
    let list = [home(), vec![file("/home/me/a", &[b"content"])]].concat();
    store.put_page(run, 0, list).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    store.sweep().await.unwrap();
    assert_eq!(read_back(store, run.run).await, [b"content"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_sweep_forgets_while_a_run_asks_is_sent_again() {
    let folders = Folders::new("window-asked");
    let id = ChunkId::of(b"content");
    let ask = async |store: Arc<Store>, run| store.missing_chunks(run, vec![id]).await;
    let (store, run, missing) = forgotten_beside(&folders, ask).await;
    assert_eq!(missing.unwrap(), [id]);
    put(&store, run, b"content").await.unwrap();
    is_whole(&store, run).await;
}

/// Else how long it takes would tell that another device has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_sweep_forgets_while_a_run_sends_it_is_written_like_any_new_one() {
    let folders = Folders::new("window-sent");
    let ask = async |store: Arc<Store>, run| put(&store, run, b"content").await;
    let (store, run, stored) = forgotten_beside(&folders, ask).await;
    assert_eq!(stored.unwrap(), Stored::New);
    is_whole(&store, run).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_sweep_forgets_while_a_run_lists_it_is_not_taken() {
    let folders = Folders::new("window-listed");
    let list = [home(), vec![file("/home/me/a", &[b"content"])]].concat();
    let ask = async |store: Arc<Store>, run| store.put_page(run, 0, list).await;
    let (store, run, listed) = forgotten_beside(&folders, ask).await;
    assert!(matches!(listed, Err(StoreError::ChunksMissing)));
    put(&store, run, b"content").await.unwrap();
    is_whole(&store, run).await;
}
