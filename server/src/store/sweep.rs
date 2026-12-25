//! The sweep: marks what the snapshots name and deletes the rest.

use std::collections::HashSet;
use std::fs::DirEntry;
use std::io;
use std::sync::atomic::Ordering;

use super::tally::Tally;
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
    /// Nothing was looked at: the second copy has the names of all its files in memory.
    CopyRunning,
}

impl Store {
    /// Deletes the chunks and pages that neither a snapshot names nor a run that broke off and may
    /// go on. Backups that run go on beside it, see [`super::held`]; one that wants to start stops
    /// it. A device also forgets that it sent what it has no backup of: else the answer to "is it
    /// there?" would tell whether another device has the same.
    ///
    /// If the file list of a single snapshot cannot be read or does not fit its manifest, nothing is
    /// deleted: what it names is unknown.
    pub async fn sweep(&self) -> Result<Sweep, StoreError> {
        let Ok(names) = self.names.clone().try_lock_owned() else {
            return Ok(Sweep::CopyRunning);
        };
        let gate = self.gate.clone().lock_owned().await;
        self.release_ballast();
        // The database may be an older copy that does not know every snapshot. So what only a
        // manifest tells is taken in first, and nothing is deleted as long as one does not fit.
        self.db.drop_bases().await?;
        let gone = self.unswept().await?;
        self.drop_gone().await?;
        self.adopt_unknown().await?;
        #[cfg(feature = "faults")]
        self.reach(super::faults::Point::Adopted).await?;
        // Asked before what is running: what these left behind is held by nobody.
        let loose = self.loose_runs().await?;
        let running = self.db.all_running().await?;
        let sweeping = self.held.sweep(&running);
        // A run whose manifest was written, but whose end the database did not take, may have been
        // running before and be over now: its pages are only in the manifest then. Whoever runs
        // when nothing is left to take in had all its pages in the list read before that.
        let pages = loop {
            let pages = self.db.pages_in_use().await?;
            if self.adopt_unknown().await? == 0 {
                break pages;
            }
        };
        let limited = self.limited_devices().await?;
        let mut tally = Tally::new(&limited, &running, &pages);
        if !self.check_manifests().await? {
            return Ok(Sweep::Interrupted(Swept::default()));
        }
        let mut pages_in_use = HashSet::new();
        let mut chunks_in_use = HashSet::new();
        // Those the pages are of, too: one that was removed since they were read is no longer in the
        // database, and its pages would end the list for every device after it.
        let mut devices = self.db.devices().await?;
        devices.extend(pages.iter().map(|page| page.device));
        devices.sort_unstable();
        devices.dedup();
        let mut pages = pages.into_iter().peekable();
        for device in devices {
            let mut own = HashSet::new();
            while let Some(page) = pages.next_if(|page| page.device == device) {
                if self.waiting_runs.load(Ordering::SeqCst) > 0 {
                    return Ok(Sweep::Interrupted(Swept::default()));
                }
                pages_in_use.insert(page.object.short());
                let listing = match self.read_listing(page.run, page.object).await {
                    // Whoever goes on with a run that broke off reads these files again.
                    Err(StoreError::FileList { .. }) if !page.is_needed => continue,
                    read => read?,
                };
                // The blocks of an image count like the chunks of files: whatever a page names
                // stays.
                let refs = listing.refs();
                let named = refs
                    .iter()
                    .map(|chunk| self.chunks.name_of(&chunk.id).short());
                let named: Vec<u128> = named.collect();
                tally.list(&page, named.iter().copied());
                own.extend(named);
            }
            if !self.forget_unnamed(device, &own).await? {
                return Ok(Sweep::Interrupted(Swept::default()));
            }
            chunks_in_use.extend(own);
        }
        // What is not read is not known to be in use. Whatever leads here, nothing goes.
        if let Some(page) = pages.next() {
            return Err(StoreError::PagesMissing(page.run));
        }
        for report in self.db.reports_in_use().await? {
            pages_in_use.insert(report.short());
        }
        let (chunks, pages) = (self.chunks.clone(), self.pages.clone());
        let waiting = self.waiting_runs.clone();
        let locks = self.locks.clone();
        let running = self.held.clone();
        // Before anything goes: whoever misses an object and then sees the old number knows that no
        // sweep took it.
        self.deletions.fetch_add(1, Ordering::SeqCst);
        let (sweep, chunks_gone, tally, held) = blocking(move || {
            // Moved in: were this request dropped, the deleting would go on, and no run may start
            // before it ended, not even in another server.
            let held = (gate, locks, names, sweeping);
            let stop = || waiting.load(Ordering::SeqCst) > 0;
            let mut swept = Swept::default();
            let mut gone = Vec::new();
            let mut complete;
            let mut may_go = |name: u128, file: &DirEntry, in_use: &HashSet<u128>| {
                let bytes = || file.metadata().map_or(0, |meta| meta.len());
                tally.see(name, &running, bytes);
                match in_use.contains(&name) {
                    true => None,
                    false => running.release(name),
                }
            };
            (swept.chunks, complete) = chunks.remove_where(
                |name, file| may_go(name.short(), file, &chunks_in_use),
                stop,
                |name| gone.push(name.short()),
            )?;
            if complete {
                (swept.pages, complete) = pages.remove_where(
                    |name, file| may_go(name.short(), file, &pages_in_use),
                    stop,
                    |_| {},
                )?;
            }
            // On an empty mount point nothing was found, and nothing gave its space back.
            if !chunks.is_there() || !pages.is_there() {
                return Err(ObjectError::Io(io::ErrorKind::NotFound.into()).into());
            }
            let sweep = match complete {
                true => Sweep::Done(swept),
                false => Sweep::Interrupted(swept),
            };
            Ok((sweep, gone, tally, held))
        })
        .await?;
        // Still held: a run that starts now would send chunks this is about to forget. One that runs
        // may have sent some of them again.
        let kept = |chunk: u128| self.held.holds_any(chunk);
        self.db.forget_chunks(&chunks_gone, kept).await?;
        if matches!(sweep, Sweep::Done(_)) {
            self.note_swept(&gone, &loose, tally).await?;
        }
        drop(held);
        Ok(sweep)
    }

    /// Forgets which chunks a device has sent, but for those `own` names and those its runs count on
    /// right now. `false` when a run wants to start.
    async fn forget_unnamed(&self, device: i64, own: &HashSet<u128>) -> Result<bool, StoreError> {
        let kept = |chunk: u128| own.contains(&chunk) || self.held.holds(device, chunk);
        let mut after = None;
        loop {
            if self.waiting_runs.load(Ordering::SeqCst) > 0 {
                return Ok(false);
            }
            let known = self.db.chunks_after(device, after).await?;
            let Some(last) = known.last() else {
                return Ok(true);
            };
            after = Some(*last);
            self.db.forget_known(device, &known, kept).await?;
        }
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
        let root = crate::place::place("sweep").join(test);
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
            reason: None,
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
