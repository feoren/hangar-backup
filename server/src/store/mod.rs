//! The store: encrypted chunks and file lists as files, snapshots in SQLite (ADR 0001).
//!
//! Everything lies in the data folder, the master key alone in the config folder. A run stores
//! its chunks first, then the pages that name them, and ends as a snapshot. [`Store::sweep`]
//! deletes what no snapshot names any more.
//!
//! A run only names chunks its device has sent itself, at some time, and that are there. So a
//! snapshot is complete once its pages are: nothing is deleted while a run is running.

mod db;
pub(crate) mod files;
mod key;
mod objects;
mod runs;
mod sweep;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError};

use hangar_backup_protocol::agent::{
    FinishRun, StartedRun, MAX_PAGE_BYTES, MAX_PAGE_CHUNKS, MAX_PAGE_ENTRIES,
};
use hangar_backup_protocol::{
    BackupKind, ChunkId, ChunkRef, Entry, EntryKind, PathError, RunState, RunStats, Warning,
    MAX_CHUNK_BYTES, MAX_MESSAGE_CHARS, MAX_PATH_BYTES, MAX_WARNINGS,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

pub use key::{KeyError, KEY_FILE};
pub use objects::{ObjectError, ObjectName, Removed, Stored};
pub use runs::{NewRun, RunOf};
pub use sweep::{Sweep, Swept};

use db::Db;
use key::MasterKey;
use objects::Objects;

const DATABASE_FILE: &str = "hangar-backup.db";
const LOCK_FILE: &str = "hangar-backup.lock";
const CHUNKS: &str = "chunks";
const PAGES: &str = "pages";
/// Encryption, compression and the disk at the same time; more wait. It bounds the memory too.
const MAX_WORK: usize = 4;
/// So no device keeps the others waiting.
const MAX_WORK_PER_DEVICE: usize = 2;
/// Backups stop before the disk is full: SQLite needs space even to open its database, and
/// without it nobody could delete anything.
const DISK_RESERVE: u64 = 1024 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    Object(#[from] ObjectError),
    #[error("the folder {path}: {source}")]
    Folder { path: PathBuf, source: io::Error },
    #[error("another server already uses the folder {0}")]
    InUse(PathBuf),
    #[error("there are backups, but their database {0} is missing or empty")]
    DatabaseLost(PathBuf),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("updating the database: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("there is no job {0} for this device")]
    NoJob(i64),
    #[error("run {0} is not running")]
    NotRunning(i64),
    #[error("{0} is not a snapshot")]
    NoSnapshot(i64),
    #[error("page {page} of run {run} was already stored with other content")]
    PageConflict { run: i64, page: u32 },
    #[error("pages of the file list of run {0} are missing")]
    PagesMissing(i64),
    #[error("the file list names chunks this device has not sent, or with another length")]
    ChunksMissing,
    #[error("a page of the file list holds too much")]
    PageLimits,
    #[error("a chunk is never empty")]
    EmptyChunk,
    #[error("an entry of the file list is invalid: {0}")]
    Entry(#[from] PathError),
    #[error("a run ends as succeeded, warnings, failed or cancelled")]
    NotAnEnd,
    #[error("the file list of snapshot {snapshot} cannot be read: {source}")]
    FileList { snapshot: i64, source: ObjectError },
    #[error("the server is stopping")]
    Stopping,
}

pub struct Store {
    db: Db,
    chunks: Arc<Objects>,
    pages: Arc<Objects>,
    key: MasterKey,
    /// Held while a run is registered and during a whole sweep: a run counts on chunks that no
    /// snapshot names yet, so the two must not overlap.
    gate: Arc<Mutex<()>>,
    /// Runs that wait for the gate. A sweep gives way to them.
    waiting_runs: Arc<AtomicUsize>,
    work: Arc<Semaphore>,
    device_work: std::sync::Mutex<HashMap<i64, Arc<Semaphore>>>,
    reserve: u64,
    /// Keep a second server out of both folders. The system lets go of them when the process
    /// ends.
    locks: Arc<[fs::File; 2]>,
}

/// What a run could not read, and why it failed. Names files, so it is stored encrypted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub warnings: Vec<Warning>,
    pub message: Option<String>,
}

impl Report {
    /// The lengths are the device's, so they are cut here.
    fn new(mut warnings: Vec<Warning>, message: Option<String>) -> Self {
        warnings.truncate(MAX_WARNINGS);
        for warning in &mut warnings {
            let end = warning.path.floor_char_boundary(MAX_PATH_BYTES);
            warning.path.truncate(end);
            warning.message = shortened(&warning.message);
        }
        Self {
            warnings,
            message: message.as_deref().map(shortened),
        }
    }
}

fn shortened(message: &str) -> String {
    message.chars().take(MAX_MESSAGE_CHARS).collect()
}

impl Store {
    /// Opens the store, or sets up a new one with a new master key when both folders are empty.
    /// Fails, and changes neither key nor database nor backups, when they do not belong together.
    pub async fn open(data: &Path, config: &Path) -> Result<Self, StoreError> {
        for folder in [data, config] {
            fs::create_dir_all(folder).map_err(folder_error(folder))?;
        }
        let locks = Arc::new([lock(data)?, lock(config)?]);
        let database = data.join(DATABASE_FILE);
        let roots = [data.join(CHUNKS), data.join(PAGES)];
        // To SQLite an empty file is a new database.
        let has_database = match fs::metadata(&database) {
            Ok(file) => file.len() > 0,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(folder_error(data)(error)),
        };
        let mut has_objects = false;
        for root in &roots {
            has_objects |= Objects::any_in(root).map_err(folder_error(root))?;
        }
        // Without its database every backup looks unused, and a sweep would delete it.
        if has_objects && !has_database {
            return Err(StoreError::DatabaseLost(database));
        }
        for root in &roots {
            Objects::remove_half_written(root).map_err(folder_error(root))?;
        }
        let db = Db::open(&database).await?;
        let key_id = db.key_id().await?;
        let key = match (&key_id, MasterKey::load(config)?) {
            (Some(id), Some(key)) if *id == key.id() => key,
            (Some(_), Some(_)) => return Err(KeyError::Wrong(config.join(KEY_FILE)).into()),
            (Some(_), None) => return Err(KeyError::Missing(config.join(KEY_FILE)).into()),
            (None, _) if has_objects => return Err(StoreError::DatabaseLost(database)),
            (None, Some(key)) => key,
            (None, None) => {
                let key = MasterKey::generate()?;
                key.save(config)?;
                key
            }
        };
        db.migrate().await?;
        if key_id.is_none() {
            db.set_key_id(&key.id()).await?;
        }
        // Cut off by the end of the last server.
        db.fail_runs(i64::MAX).await?;
        let [chunks, pages] = roots;
        let chunks = Objects::open(chunks, &key, "chunk", MAX_CHUNK_BYTES as usize)
            .map_err(folder_error(data))?;
        let pages =
            Objects::open(pages, &key, "page", MAX_PAGE_BYTES).map_err(folder_error(data))?;
        Ok(Self {
            db,
            chunks: Arc::new(chunks),
            pages: Arc::new(pages),
            key,
            work: Arc::new(Semaphore::new(MAX_WORK)),
            device_work: std::sync::Mutex::default(),
            reserve: DISK_RESERVE,
            gate: Arc::default(),
            waiting_runs: Arc::default(),
            locks,
        })
    }

    /// Stops a sweep and writes the database's journal back; nothing is lost without it.
    pub async fn close(self) {
        // Never taken back: for the sweep a run waits from now on.
        self.waiting_runs.fetch_add(1, Ordering::SeqCst);
        self.db.close().await;
    }

    /// The database, for what is not a backup: admin, sessions, devices.
    pub fn pool(&self) -> SqlitePool {
        self.db.pool.clone()
    }

    pub fn recovery_key(&self) -> Zeroizing<String> {
        self.key.to_recovery_key()
    }

    /// Bytes that stay free on the disk.
    pub fn set_reserve(&mut self, bytes: u64) {
        self.reserve = bytes;
    }

    /// Files and encryption would hold up every other request on the async threads. The permit
    /// goes along: the work goes on when its request is dropped.
    async fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let permit = self.work.clone().acquire_owned().await;
        let permit = permit.map_err(|_| StoreError::Stopping)?;
        blocking(move || {
            let _permit = permit;
            work()
        })
        .await
    }

    /// A device's turn to work: first among its own requests, then among all. Covers the
    /// database as well, where a long list of chunks takes its time.
    async fn turn(&self, device: i64) -> Result<[OwnedSemaphorePermit; 2], StoreError> {
        let own = self
            .device_work
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(device)
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_WORK_PER_DEVICE)))
            .clone();
        let stopping = |_| StoreError::Stopping;
        let own = own.acquire_owned().await.map_err(stopping)?;
        let all = self.work.clone().acquire_owned().await.map_err(stopping)?;
        Ok([own, all])
    }

    /// Fails unless this device has this run and it is running.
    pub async fn check_running(&self, of: RunOf) -> Result<(), StoreError> {
        self.db.running(of).await.map(drop)
    }

    /// Registers a run. A sweep in progress stops for it. Until there are file lists to compare
    /// with (ADR 0002, step 5), every run is a full one.
    pub async fn start_run(&self, new: NewRun) -> Result<StartedRun, StoreError> {
        let kind = BackupKind::Full;
        let _waiting = Waiting::new(&self.waiting_runs);
        let _gate = self.gate.lock().await;
        Ok(StartedRun {
            run_id: self.db.insert_run(NewRun { kind, ..new }).await?,
            kind,
            baseline: None,
            chunk_seed: self.key.chunk_seed(),
        })
    }

    /// The ids the device has to send, in the order asked: those it never sent, whoever else did,
    /// and those that are gone. A full run also has every chunk read again, so a damaged one is
    /// replaced instead of being passed on to the next snapshot.
    pub async fn missing_chunks(
        &self,
        of: RunOf,
        ids: Vec<ChunkId>,
    ) -> Result<Vec<ChunkId>, StoreError> {
        let read = self.db.running(of).await? == BackupKind::Full;
        // The same id again would only be the same work again.
        let mut seen = HashSet::new();
        let ids: Vec<_> = ids.into_iter().filter(|id| seen.insert(*id)).collect();
        let turn = self.turn(of.device).await?;
        let names: Vec<_> = ids.iter().map(|id| self.chunks.name_of(id)).collect();
        let shorts: Vec<_> = names.iter().map(ObjectName::short).collect();
        let known = self.db.known_chunks(of.device, &shorts).await?;
        let chunks = self.chunks.clone();
        blocking(move || {
            let _turn = turn;
            let mut missing = Vec::new();
            for ((id, name), known) in ids.into_iter().zip(names).zip(known) {
                let there = match known {
                    None => false,
                    Some(_) if !read => chunks.contains(&name).map_err(ObjectError::Io)?,
                    Some(len) => match chunks.get(&name) {
                        Ok(plain) => plain.len() == chunks.mask(&name, len) as usize,
                        // One bad sector must not end the backup that could replace the chunk.
                        Err(_) => false,
                    },
                };
                if !there {
                    missing.push(id);
                }
            }
            Ok(missing)
        })
        .await
    }

    /// Stores a chunk for good, if it is what the device says it is.
    pub async fn put_chunk(
        &self,
        of: RunOf,
        id: ChunkId,
        plain: Vec<u8>,
    ) -> Result<Stored, StoreError> {
        let len = u32::try_from(plain.len()).unwrap_or(u32::MAX);
        if len == 0 {
            return Err(StoreError::EmptyChunk);
        }
        self.db.running(of).await?;
        let (chunks, reserve) = (self.chunks.clone(), self.reserve);
        let turn = self.turn(of.device).await?;
        let (name, stored) = blocking(move || {
            let _turn = turn;
            Ok(chunks.put(&id, &plain, reserve)?)
        })
        .await?;
        self.db
            .add_known_chunk(of.device, name.short(), self.chunks.mask(&name, len))
            .await?;
        Ok(stored)
    }

    pub async fn chunk(&self, id: ChunkId) -> Result<Vec<u8>, StoreError> {
        let chunks = self.chunks.clone();
        self.work(move || Ok(chunks.get(&chunks.name_of(&id))?))
            .await
    }

    /// Stores one page of a run's file list. Every chunk it names must be there.
    pub async fn put_page(
        &self,
        of: RunOf,
        page: u32,
        entries: Vec<Entry>,
    ) -> Result<(), StoreError> {
        self.db.running(of).await?;
        entries.iter().try_for_each(Entry::validate)?;
        let mut refs: Vec<ChunkRef> = Vec::new();
        for entry in &entries {
            if let EntryKind::File { chunks, .. } = &entry.kind {
                refs.extend(chunks);
            }
        }
        if entries.len() > MAX_PAGE_ENTRIES || (entries.len() > 1 && refs.len() > MAX_PAGE_CHUNKS) {
            return Err(StoreError::PageLimits);
        }
        let names: Vec<_> = refs
            .iter()
            .map(|chunk| self.chunks.name_of(&chunk.id))
            .collect();
        let shorts: Vec<_> = names.iter().map(ObjectName::short).collect();
        let turn = self.turn(of.device).await?;
        let known = self.db.known_chunks(of.device, &shorts).await?;
        let mut asked = refs.iter().zip(&names).zip(known);
        if asked.any(|((chunk, name), len)| len != Some(self.chunks.mask(name, chunk.len))) {
            return Err(StoreError::ChunksMissing);
        }
        let (chunks, pages, reserve) = (self.chunks.clone(), self.pages.clone(), self.reserve);
        let name = blocking(move || {
            let _turn = turn;
            for name in &names {
                if !chunks.contains(name).map_err(ObjectError::Io)? {
                    return Err(StoreError::ChunksMissing);
                }
            }
            put_json(&pages, &entries, reserve)
        })
        .await?;
        self.db.insert_page(of, page, &name).await
    }

    /// Takes the sign of life down and tells whether the admin wants the run to end.
    pub async fn progress(&self, of: RunOf, stats: &RunStats) -> Result<bool, StoreError> {
        self.db.progress(of, stats).await
    }

    pub async fn cancel_run(&self, run: i64) -> Result<(), StoreError> {
        self.db.cancel(run).await
    }

    /// Ends the runs without a sign of life since `before_ms` and names them.
    pub async fn fail_runs(&self, before_ms: i64) -> Result<Vec<i64>, StoreError> {
        self.db.fail_runs(before_ms).await
    }

    /// One page of a snapshot's file list, `None` after the last one.
    pub async fn page(&self, snapshot: i64, page: u32) -> Result<Option<Vec<Entry>>, StoreError> {
        match self.db.page(snapshot, page).await? {
            Some(name) => Ok(Some(self.read_page(snapshot, name).await?)),
            None => Ok(None),
        }
    }

    async fn read_page(&self, snapshot: i64, name: ObjectName) -> Result<Vec<Entry>, StoreError> {
        let pages = self.pages.clone();
        self.work(move || {
            let read = || {
                let plain = pages.get(&name)?;
                serde_json::from_slice(&plain).map_err(|_| ObjectError::Damaged(name))
            };
            read().map_err(|source| StoreError::FileList { snapshot, source })
        })
        .await
    }

    /// Ends a run. A snapshot must have all its pages. The same end again is fine.
    pub async fn finish_run(&self, of: RunOf, mut end: FinishRun) -> Result<(), StoreError> {
        if end.state == RunState::Running {
            return Err(StoreError::NotAnEnd);
        }
        self.db.ending(of, end.state).await?;
        // Never a success that hides something.
        let hides = !end.warnings.is_empty() || end.stats.files_skipped > 0;
        if end.state == RunState::Succeeded && hides {
            end.state = RunState::Warnings;
        }
        let report = Report::new(end.warnings, end.message);
        let report = if report == Report::default() {
            None
        } else {
            let (pages, reserve) = (self.pages.clone(), self.reserve);
            let turn = self.turn(of.device).await?;
            Some(
                blocking(move || {
                    let _turn = turn;
                    match put_json(&pages, &report, reserve) {
                        // That the disk is full must still fit on it, a long list need not.
                        Err(StoreError::Object(ObjectError::Full(_))) => {
                            put_json(&pages, &Report::new(Vec::new(), report.message), 0)
                        }
                        stored => stored,
                    }
                })
                .await?,
            )
        };
        self.db
            .finish_run(of, end.state, end.pages, &end.stats, report.as_ref())
            .await
    }

    /// What a run had to say at its end; empty when it ended without words.
    pub async fn report(&self, run: i64) -> Result<Report, StoreError> {
        let Some(name) = self.db.report(run).await? else {
            return Ok(Report::default());
        };
        let pages = self.pages.clone();
        self.work(move || {
            let plain = pages.get(&name)?;
            Ok(serde_json::from_slice(&plain).map_err(|_| ObjectError::Damaged(name))?)
        })
        .await
    }

    /// Forgets a snapshot. Its space comes back with the next [`Store::sweep`].
    pub async fn delete_snapshot(&self, snapshot: i64) -> Result<(), StoreError> {
        self.db.delete_snapshot(snapshot).await
    }
}

fn put_json(
    pages: &Objects,
    value: &impl Serialize,
    reserve: u64,
) -> Result<ObjectName, StoreError> {
    let plain = serde_json::to_vec(value).map_err(|error| ObjectError::Io(error.into()))?;
    Ok(pages.put(&ChunkId::of(&plain), &plain, reserve)?.0)
}

/// Counts a waiting run, also when its request is dropped while it waits.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn lock(data: &Path) -> Result<fs::File, StoreError> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join(LOCK_FILE))
        .map_err(folder_error(data))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(StoreError::InUse(data.into())),
        Err(fs::TryLockError::Error(error)) => Err(folder_error(data)(error)),
    }
}

fn folder_error(path: &Path) -> impl Fn(io::Error) -> StoreError + '_ {
    move |source| StoreError::Folder {
        path: path.into(),
        source,
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => Err(StoreError::Stopping),
    }
}
