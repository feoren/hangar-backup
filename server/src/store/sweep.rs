//! The sweep: marks what the snapshots name and deletes the rest.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use super::{blocking, Removed, Store, StoreError};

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
    /// Nothing was looked at: the second copy has the names of all its files in memory.
    CopyRunning,
}

impl Store {
    /// Deletes the chunks and pages that neither a snapshot names nor a run that broke off and may
    /// go on. If the file list of a single snapshot cannot be read or does not fit its manifest,
    /// nothing is deleted: what it names is unknown.
    pub async fn sweep(&self) -> Result<Sweep, StoreError> {
        let Ok(names) = self.names.clone().try_lock_owned() else {
            return Ok(Sweep::CopyRunning);
        };
        let gate = self.gate.clone().lock_owned().await;
        if self.db.any_running().await? {
            return Ok(Sweep::BackupRunning);
        }
        // The database may be an older copy that does not know every snapshot. So what only a
        // manifest tells is taken in first, and nothing is deleted as long as one does not fit.
        let gone = self.unswept().await?;
        self.drop_gone().await?;
        self.adopt_unknown().await?;
        let pages = self.db.pages_in_use().await?;
        if !self.check_manifests().await? {
            return Ok(Sweep::Interrupted(Swept::default()));
        }
        let mut pages_in_use = HashSet::new();
        let mut chunks_in_use = HashSet::new();
        for (run, is_snapshot, page) in pages {
            if self.waiting_runs.load(Ordering::SeqCst) > 0 {
                return Ok(Sweep::Interrupted(Swept::default()));
            }
            pages_in_use.insert(page.short());
            let listing = match self.read_listing(run, page).await {
                // Whoever goes on with a run that broke off reads these files again.
                Err(StoreError::FileList { .. }) if !is_snapshot => continue,
                read => read?,
            };
            // The blocks of an image count like the chunks of files: whatever a page names stays.
            chunks_in_use.extend(
                listing
                    .refs()
                    .iter()
                    .map(|chunk| self.chunks.name_of(&chunk.id).short()),
            );
        }
        for report in self.db.reports_in_use().await? {
            pages_in_use.insert(report.short());
        }
        let (chunks, pages) = (self.chunks.clone(), self.pages.clone());
        let waiting = self.waiting_runs.clone();
        let locks = self.locks.clone();
        // Before anything goes: whoever misses an object and then sees the old number knows that no
        // sweep took it.
        self.deletions.fetch_add(1, Ordering::SeqCst);
        let (sweep, chunks_gone, held) = blocking(move || {
            // Moved in: were this request dropped, the deleting would go on, and no run may start
            // before it ended, not even in another server.
            let held = (gate, locks, names);
            let stop = || waiting.load(Ordering::SeqCst) > 0;
            let mut swept = Swept::default();
            let mut gone = Vec::new();
            let mut complete;
            (swept.chunks, complete) = chunks.remove_unless(
                |name| chunks_in_use.contains(&name.short()),
                stop,
                |name| gone.push(name.short()),
            )?;
            if complete {
                (swept.pages, complete) = pages.remove_unless(
                    |name| pages_in_use.contains(&name.short()),
                    stop,
                    |_| {},
                )?;
            }
            let sweep = match complete {
                true => Sweep::Done(swept),
                false => Sweep::Interrupted(swept),
            };
            Ok((sweep, gone, held))
        })
        .await?;
        // Still held: a run that starts now would send chunks this is about to forget.
        self.db.forget_chunks(&chunks_gone).await?;
        if matches!(sweep, Sweep::Done(_)) {
            self.note_swept(&gone).await?;
        }
        drop(held);
        Ok(sweep)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use hangar_backup_protocol::agent::FinishRun;
    use hangar_backup_protocol::{BackupKind, ChunkId, RunState, RunStats, Trigger};

    use super::*;
    use crate::store::{NewRun, RunOf};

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

    /// A device with one job, straight into the database.
    async fn add_job(store: &Store, token: u8) -> NewRun {
        let device: i64 = sqlx::query_scalar(
            "INSERT INTO devices (name, platform, os_version, agent_version, token_hash, enrolled_ms)
             VALUES ('d', 'linux', '1', '1', ?, 0) RETURNING id",
        )
        .bind([token; 32].as_slice())
        .fetch_one(&store.pool())
        .await
        .unwrap();
        let job: i64 = sqlx::query_scalar(
            r#"INSERT INTO jobs (device_id, settings) VALUES (?, '{"paths":["/"]}') RETURNING id"#,
        )
        .bind(device)
        .fetch_one(&store.pool())
        .await
        .unwrap();
        NewRun {
            device,
            job,
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
        }
    }

    async fn start(store: &Store, new: NewRun) -> RunOf {
        RunOf {
            device: new.device,
            run: store.start_run(new, None).await.unwrap().run_id,
        }
    }

    fn end(state: RunState, pages: u32) -> FinishRun {
        FinishRun {
            state,
            pages,
            stats: RunStats::default(),
            warnings: Vec::new(),
            message: None,
        }
    }

    #[tokio::test]
    async fn a_run_waits_for_the_gate_and_a_dropped_one_is_not_counted() {
        let store = open(&folder("gate")).await.unwrap();
        let job = add_job(&store, 1).await;
        let gate = store.gate.clone().lock_owned().await;
        let early = tokio::time::timeout(Duration::from_millis(100), store.start_run(job, None));
        assert!(early.await.is_err(), "a run started during a sweep");
        assert_eq!(store.waiting_runs.load(Ordering::SeqCst), 0);
        drop(gate);
        start(&store, job).await;
    }

    #[tokio::test]
    async fn a_waiting_run_stops_the_sweep() {
        let store = open(&folder("waiting")).await.unwrap();
        let job = add_job(&store, 1).await;
        let run = start(&store, job).await;
        let id = ChunkId::of(b"unused");
        store.put_chunk(run, id, b"unused".to_vec()).await.unwrap();
        let failed = end(RunState::Failed, 0);
        store.finish_run(run, failed).await.unwrap();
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

    /// A run that starts the moment the files are gone sends them anew; the sweep must not forget
    /// those afterwards.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_run_after_a_sweep_keeps_what_it_sends() {
        let store = std::sync::Arc::new(open(&folder("forget")).await.unwrap());
        let job = add_job(&store, 1).await;
        let run = start(&store, job).await;
        let id = ChunkId::of(b"again");
        store.put_chunk(run, id, b"again".to_vec()).await.unwrap();
        let failed = end(RunState::Failed, 0);
        store.finish_run(run, failed).await.unwrap();
        // Holds the sweep up between the files and the database.
        let database = store.db.quick.acquire().await.unwrap();
        let sweeping = tokio::spawn({
            let store = store.clone();
            async move { store.sweep().await.unwrap() }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        let early = tokio::time::timeout(Duration::from_millis(300), store.start_run(job, None));
        assert!(
            early.await.is_err(),
            "a run started before the sweep was over"
        );
        drop(database);
        sweeping.await.unwrap();
        let run = start(&store, job).await;
        assert_eq!(store.missing_chunks(run, vec![id]).await.unwrap(), [id]);
    }
}
