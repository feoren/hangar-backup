//! The sweep: marks what the snapshots name and deletes the rest.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use hangar_backup_protocol::EntryKind;

use super::{blocking, ObjectError, Removed, Store, StoreError};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    pub chunks: Removed,
    pub pages: Removed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    Done(Swept),
    /// A run wanted to start, or the server stops. The next sweep goes on.
    Interrupted(Swept),
    /// Nothing was looked at: a backup is running.
    BackupRunning,
}

impl Store {
    /// Deletes the chunks and pages no snapshot names. If a single file list cannot be read,
    /// nothing is deleted: what it names is unknown.
    pub async fn sweep(&self) -> Result<Sweep, StoreError> {
        let gate = self.gate.clone().lock_owned().await;
        if self.db.any_running().await? {
            return Ok(Sweep::BackupRunning);
        }
        let mut pages_in_use = HashSet::new();
        let mut chunks_in_use = HashSet::new();
        for (snapshot, page) in self.db.pages_in_use().await? {
            if self.waiting_runs.load(Ordering::SeqCst) > 0 {
                return Ok(Sweep::Interrupted(Swept::default()));
            }
            pages_in_use.insert(page.short());
            for entry in self.read_page(snapshot, page).await? {
                if let EntryKind::File { chunks, .. } = entry.kind {
                    chunks_in_use.extend(
                        chunks
                            .iter()
                            .map(|chunk| self.chunks.name_of(&chunk.id).short()),
                    );
                }
            }
        }
        let (chunks, pages) = (self.chunks.clone(), self.pages.clone());
        let waiting = self.waiting_runs.clone();
        let locks = self.locks.clone();
        blocking(move || {
            // Moved in: were this request dropped, the deleting would go on, and no run may start
            // before it ended, not even in another server.
            let (_gate, _locks) = (gate, locks);
            let stop = || waiting.load(Ordering::SeqCst) > 0;
            let mut swept = Swept::default();
            let complete;
            (swept.chunks, complete) =
                chunks.remove_unless(|name| chunks_in_use.contains(&name.short()), stop)?;
            if !complete {
                return Ok(Sweep::Interrupted(swept));
            }
            let complete;
            (swept.pages, complete) =
                pages.remove_unless(|name| pages_in_use.contains(&name.short()), stop)?;
            Ok::<_, ObjectError>(if complete {
                Sweep::Done(swept)
            } else {
                Sweep::Interrupted(swept)
            })
            .map_err(StoreError::from)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use hangar_backup_protocol::{ChunkId, RunState};

    use super::*;

    fn folder(test: &str) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/sweep")
            .join(test);
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    async fn open(root: &Path) -> Result<Store, StoreError> {
        Store::open(&root.join("data"), &root.join("config")).await
    }

    #[tokio::test]
    async fn a_run_waits_for_the_gate_and_a_dropped_one_is_not_counted() {
        let store = open(&folder("gate")).await.unwrap();
        let gate = store.gate.clone().lock_owned().await;
        let start = tokio::time::timeout(Duration::from_millis(100), store.start_run());
        assert!(start.await.is_err(), "a run started during a sweep");
        assert_eq!(store.waiting_runs.load(Ordering::SeqCst), 0);
        drop(gate);
        store.start_run().await.unwrap();
    }

    #[tokio::test]
    async fn a_waiting_run_stops_the_sweep() {
        let store = open(&folder("waiting")).await.unwrap();
        let run = store.start_run().await.unwrap();
        let id = ChunkId::of(b"unused");
        store.put_chunk(run, id, b"unused".to_vec()).await.unwrap();
        store.finish_run(run, RunState::Failed, 0).await.unwrap();
        store.waiting_runs.store(1, Ordering::SeqCst);
        let nothing = Sweep::Interrupted(Swept::default());
        assert_eq!(store.sweep().await.unwrap(), nothing);
        store.waiting_runs.store(0, Ordering::SeqCst);
        let Sweep::Done(swept) = store.sweep().await.unwrap() else {
            panic!("nothing stops this one");
        };
        assert_eq!(swept.chunks.objects, 1);
    }

    /// The thread that deletes may outlive its request and the store.
    #[tokio::test]
    async fn the_folders_stay_locked_while_a_sweep_deletes() {
        let root = folder("locked");
        let store = open(&root).await.unwrap();
        let held_by_the_thread = store.locks.clone();
        store.close().await;
        assert!(matches!(open(&root).await, Err(StoreError::InUse(_))));
        drop(held_by_the_thread);
        open(&root).await.unwrap();
    }
}
