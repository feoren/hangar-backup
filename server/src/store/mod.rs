//! The store: encrypted chunks and file lists as files, snapshots in SQLite (ADR 0001).
//!
//! Everything lies in the data folder, the master key alone in the config folder. A run stores
//! its chunks first, then the pages that name them, and ends as a snapshot. [`Store::sweep`]
//! deletes what no snapshot names any more.

mod db;
pub(crate) mod files;
mod key;
mod objects;
mod sweep;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use hangar_backup_protocol::{ChunkId, Entry, PathError, RunState, MAX_CHUNK_BYTES};
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

pub use key::{KeyError, KEY_FILE};
pub use objects::{ObjectError, ObjectName, Removed, Stored};
pub use sweep::{Sweep, Swept};

use db::Db;
use key::MasterKey;
use objects::Objects;

const DATABASE_FILE: &str = "hangar-backup.db";
const LOCK_FILE: &str = "hangar-backup.lock";
const CHUNKS: &str = "chunks";
const PAGES: &str = "pages";
/// Plain bytes of one page. It only matters for the page of a single huge file: at about 1 MiB a
/// chunk this is a file of about 1.5 TB.
const MAX_PAGE_BYTES: usize = 128 * 1024 * 1024;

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
    #[error("run {0} is not running")]
    NotRunning(i64),
    #[error("{0} is not a snapshot")]
    NoSnapshot(i64),
    #[error("page {page} of run {run} was already stored with other content")]
    PageConflict { run: i64, page: u32 },
    #[error("pages of the file list of run {0} are missing")]
    PagesMissing(i64),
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
    /// Keep a second server out of both folders. The system lets go of them when the process
    /// ends.
    locks: Arc<[fs::File; 2]>,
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
        db.fail_running_runs().await?;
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
        self.db.pool()
    }

    pub fn recovery_key(&self) -> Zeroizing<String> {
        self.key.to_recovery_key()
    }

    /// Registers a run. A sweep in progress stops for it.
    pub async fn start_run(&self) -> Result<i64, StoreError> {
        let _waiting = Waiting::new(&self.waiting_runs);
        let _gate = self.gate.lock().await;
        self.db.insert_run().await
    }

    /// The ids the store does not have, in the order asked.
    pub async fn missing_chunks(
        &self,
        run: i64,
        ids: Vec<ChunkId>,
    ) -> Result<Vec<ChunkId>, StoreError> {
        self.db.check_running(run).await?;
        let chunks = self.chunks.clone();
        blocking(move || {
            let mut missing = Vec::new();
            for id in ids {
                if !chunks
                    .contains(&chunks.name_of(&id))
                    .map_err(ObjectError::Io)?
                {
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
        run: i64,
        id: ChunkId,
        plain: Vec<u8>,
    ) -> Result<Stored, StoreError> {
        if plain.is_empty() {
            return Err(StoreError::EmptyChunk);
        }
        self.db.check_running(run).await?;
        let chunks = self.chunks.clone();
        blocking(move || Ok(chunks.put(&id, &plain)?.1)).await
    }

    pub async fn chunk(&self, id: ChunkId) -> Result<Vec<u8>, StoreError> {
        let chunks = self.chunks.clone();
        blocking(move || Ok(chunks.get(&chunks.name_of(&id))?)).await
    }

    /// Stores one page of a run's file list.
    pub async fn put_page(
        &self,
        run: i64,
        page: u32,
        entries: Vec<Entry>,
    ) -> Result<(), StoreError> {
        self.db.check_running(run).await?;
        let pages = self.pages.clone();
        let name = blocking(move || {
            entries.iter().try_for_each(Entry::validate)?;
            let plain =
                serde_json::to_vec(&entries).map_err(|error| ObjectError::Io(error.into()))?;
            Ok(pages.put(&ChunkId::of(&plain), &plain)?.0)
        })
        .await?;
        self.db.insert_page(run, page, &name).await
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
        blocking(move || {
            let read = || {
                let plain = pages.get(&name)?;
                serde_json::from_slice(&plain).map_err(|_| ObjectError::Damaged(name))
            };
            read().map_err(|source| StoreError::FileList { snapshot, source })
        })
        .await
    }

    /// Ends a run. A snapshot must have all its `pages`; whether every chunk they name is there
    /// and whole is not checked yet (ADR 0002, step 3).
    pub async fn finish_run(
        &self,
        run: i64,
        state: RunState,
        pages: u32,
    ) -> Result<(), StoreError> {
        if state == RunState::Running {
            return Err(StoreError::NotAnEnd);
        }
        self.db.finish_run(run, state, pages).await
    }

    /// Forgets a snapshot. Its space comes back with the next [`Store::sweep`].
    pub async fn delete_snapshot(&self, snapshot: i64) -> Result<(), StoreError> {
        self.db.delete_snapshot(snapshot).await
    }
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

/// Files and encryption would hold up every other request on the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => Err(StoreError::Stopping),
    }
}
