//! The store: encrypted chunks and file lists as files, snapshots in SQLite (ADR 0001).
//!
//! Everything lies in the data folder, the master key alone in the config folder. A run stores
//! its chunks first, then the pages that name them, and ends as a snapshot. [`Store::sweep`]
//! deletes what no snapshot names any more.
//!
//! A run that breaks off leaves the pages it has sent: the next one of its job goes on with them,
//! so the sweep spares them until that one is done or they are too old.
//!
//! A run only names chunks its device has sent itself, at some time, and that are there. So a
//! snapshot is complete once its pages are: nothing is deleted while a run is running.

mod adopt;
mod browse;
mod db;
mod earlier;
#[cfg(feature = "faults")]
pub mod faults;
pub(crate) mod files;
mod key;
mod manifest;
mod objects;
mod retention;
mod runs;
mod seal;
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
use hangar_backup_protocol::image::{total_blocks, ImageError, ImagePage, ImagePart};
use hangar_backup_protocol::{
    compare_paths, is_below, BackupKind, ChunkId, ChunkRef, Entry, EntryKind, PathError, RunState,
    RunStats, Warning, MAX_CHUNK_BYTES, MAX_MESSAGE_CHARS, MAX_PATH_BYTES, MAX_WARNINGS,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

pub use adopt::Rebuilt;
pub use browse::{Found, Search, SEARCH_PAGES};
pub use key::{KeyError, KEY_FILE};
pub use objects::{ObjectError, ObjectName, Removed, Stored};
pub use runs::{NewRun, RunOf};
pub use seal::{Seal, SealError};
pub use sweep::{Sweep, Swept};

use db::Db;
use key::MasterKey;
use manifest::Manifests;
use objects::{Objects, Sent};

const DATABASE_FILE: &str = "hangar-backup.db";
const LOCK_FILE: &str = "hangar-backup.lock";
const CHUNKS: &str = "chunks";
const PAGES: &str = "pages";
const MANIFESTS: &str = "manifests";
/// Encryption, compression and the disk at the same time; more wait. It bounds the memory too.
/// Searches through file lists at the same time: each reads many pages, and the matching runs on
/// an async thread, which a few of them leave to everything else.
const MAX_SEARCHES: usize = 3;
const MAX_WORK: usize = 4;
/// So no device keeps the others waiting.
const MAX_WORK_PER_DEVICE: usize = 2;
/// Of one run, so its manifest stays readable: at least 500 million files, or as many with 4 MiB of
/// names in every 2000.
const MAX_PAGES: u32 = 250_000;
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
    #[error(
        "there are backups, but their database {0} is missing or empty; rebuild-database makes it anew"
    )]
    DatabaseLost(PathBuf),
    #[error("the database {0} is there; move it away first to make it anew")]
    DatabaseThere(PathBuf),
    #[error("there are no manifests in {0} to make the database from")]
    NoManifests(PathBuf),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("updating the database: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),
    #[error("there is no job {0} for this device")]
    NoJob(i64),
    #[error("run {0} is not running")]
    NotRunning(i64),
    #[error("the admin cancelled the run this one would go on with")]
    Cancelled,
    #[error("{0} is not a snapshot")]
    NoSnapshot(i64),
    #[error("a device restores from snapshot {0}")]
    Restoring(i64),
    #[error("the snapshot has no such file or folder")]
    NotListed,
    #[error("the file list is not in order, names something twice or leaves the paths of the job")]
    Order,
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
    #[error("a page of the block list of an image is invalid: {0}")]
    Image(#[from] ImageError),
    #[error("this run lists files, not the blocks of an image, or the other way round")]
    WrongList,
    #[error("snapshot {0} is the image of a source and has no files to look into")]
    ImageSnapshot(i64),
    #[error("an entry of the file list is invalid: {0}")]
    Entry(#[from] PathError),
    #[error("a run ends as succeeded, warnings, failed or cancelled")]
    NotAnEnd,
    #[error("the file list of snapshot {snapshot} cannot be read: {source}")]
    FileList { snapshot: i64, source: ObjectError },
    #[error(
        "the manifest of backup {0} is damaged, and the database does not know that backup; \
         `discard-manifest {0}` gives that backup up"
    )]
    ManifestDamaged(i64),
    #[error(
        "the manifest of backup {0} names another device, job or run than the database; \
         `discard-manifest {0}` gives that backup up"
    )]
    Conflict(i64),
    #[error("the file list of backup {0} is not the one its manifest names")]
    Swapped(i64),
    #[error("the database knows backup {0}, or there is no manifest of it")]
    NotDiscarded(i64),
    #[error("files of backup {0} are gone")]
    Incomplete(i64),
    #[error("the server is stopping")]
    Stopping,
}

impl StoreError {
    /// Whether the disk of the store, or its database, is full: asking again does not help until
    /// the admin makes room.
    pub fn is_disk_full(&self) -> bool {
        match self {
            Self::Object(ObjectError::Full(_) | ObjectError::NoSpace)
            | Self::FileList {
                source: ObjectError::Full(_) | ObjectError::NoSpace,
                ..
            } => true,
            Self::Object(ObjectError::Io(error)) | Self::Folder { source: error, .. } => {
                files::is_full(error)
            }
            Self::Database(error) => is_database_full(error),
            _ => false,
        }
    }

    /// The snapshot that keeps the sweep from deleting anything, if the admin can see and delete it.
    pub fn blocking_snapshot(&self) -> Option<i64> {
        match self {
            Self::FileList { snapshot, .. }
            | Self::PagesMissing(snapshot)
            | Self::Swapped(snapshot)
            | Self::Incomplete(snapshot) => Some(*snapshot),
            _ => None,
        }
    }
}

pub struct Store {
    db: Db,
    chunks: Arc<Objects>,
    pages: Arc<Objects>,
    manifests: Arc<Manifests>,
    key: MasterKey,
    /// Held while a run is registered and during a whole sweep: a run counts on chunks that no
    /// snapshot names yet, so the two must not overlap.
    gate: Arc<Mutex<()>>,
    /// Runs that wait for the gate. A sweep gives way to them.
    waiting_runs: Arc<AtomicUsize>,
    work: Arc<Semaphore>,
    /// Searches that read the file list at the same time; the rest wait.
    searches: Semaphore,
    device_work: std::sync::Mutex<HashMap<i64, Arc<Semaphore>>>,
    /// How far the file list of each running run is. Only in memory, because it names files; a run
    /// ends with the server anyway.
    lists: std::sync::Mutex<HashMap<i64, RunList>>,
    /// The name of the last page that retention tried to count; the next round goes on after it,
    /// so that pages that cannot be read do not hold up the others. Empty: from the start.
    counted_up_to: std::sync::Mutex<Vec<u8>>,
    reserve: u64,
    /// Keep a second server out of both folders. The system lets go of them when the process
    /// ends.
    locks: Arc<[fs::File; 2]>,
}

/// The block list of a running image so far: the parts the first page named, and where the next
/// page has to begin.
#[derive(Default)]
struct ImageList {
    parts: Option<Vec<ImagePart>>,
    next_block: u64,
}

impl ImageList {
    /// Every page names the same parts, and a new one begins where the last one ended. One that
    /// comes again was checked the first time.
    fn check(&self, page: &ImagePage, new: bool) -> Result<(), StoreError> {
        if self
            .parts
            .as_ref()
            .is_some_and(|parts| *parts != page.parts)
        {
            return Err(StoreError::Order);
        }
        if new && page.first != self.next_block {
            return Err(StoreError::Order);
        }
        Ok(())
    }

    /// Whether the pages cover the whole image.
    fn complete(&self) -> bool {
        let total = self.parts.as_deref().and_then(total_blocks);
        total == Some(self.next_block)
    }
}

/// The file list of a running run so far. Whoever restores relies on its order: a folder comes
/// before what is in it, and nothing twice.
struct RunList {
    job: i64,
    /// What the job backs up; the list has nothing outside.
    paths: Vec<String>,
    next_page: u32,
    last: Option<Listed>,
    /// Set when the job backs up an image: its pages are block lists.
    image: Option<ImageList>,
}

#[derive(Clone)]
struct Listed {
    path: String,
    folder: bool,
    /// The folders it lies in, as far as they are listed, and itself when it is one.
    open: Vec<String>,
}

impl RunList {
    /// Checks a page and returns its last entry.
    fn check(&self, page: u32, entries: &[Entry]) -> Result<Option<Listed>, StoreError> {
        // A page that comes again was checked against the one before it the first time.
        let known = page == self.next_page;
        let mut before = self.last.clone().filter(|_| known);
        for entry in entries {
            let path = with_upper_drive(&entry.path);
            let in_job = |root: &String| path == *root || is_below(&path, root);
            if !self.paths.iter().any(in_job) {
                return Err(StoreError::Order);
            }
            let mut open = Vec::new();
            if let Some(before) = before {
                if compare_paths(&before.path, &entry.path).is_ge()
                    || (!before.folder && is_below(&entry.path, &before.path))
                {
                    return Err(StoreError::Order);
                }
                open = before.open;
            }
            while open
                .pop_if(|folder| !is_below(&entry.path, folder))
                .is_some()
            {}
            // Only what the job names itself may stand without its folder. A restore would have to
            // guess what the folder was, or find something else in its place.
            let listed = open.last().is_some_and(|folder| is_in(&entry.path, folder));
            if known && !listed && !self.paths.contains(&path) {
                return Err(StoreError::Order);
            }
            let folder = entry.kind == EntryKind::Directory;
            if folder {
                open.push(entry.path.clone());
            }
            before = Some(Listed {
                path: entry.path.clone(),
                folder,
                open,
            });
        }
        Ok(before)
    }
}

/// Whether `path`, which is below `folder`, lies directly in it.
fn is_in(path: &str, folder: &str) -> bool {
    let folder = folder.strip_suffix('/').unwrap_or(folder);
    !path[folder.len() + 1..].contains('/')
}

/// The agent writes drives in upper case, whatever the job says.
fn with_upper_drive(path: &str) -> String {
    let mut path = path.to_owned();
    if path.as_bytes().get(1) == Some(&b':') {
        path[..1].make_ascii_uppercase();
    }
    path
}

/// What a run could not read, and why it failed. Names files, so it is stored encrypted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub warnings: Vec<Warning>,
    pub message: Option<String>,
}

impl Report {
    /// The lengths are the device's, so they are cut here.
    pub fn new(mut warnings: Vec<Warning>, message: Option<String>) -> Self {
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

pub fn shortened(message: &str) -> String {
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
        let manifests = data.join(MANIFESTS);
        let ids = manifest::ids(&manifests).map_err(folder_error(&manifests))?;
        has_objects |= !ids.is_empty();
        // Without its database every backup looks unused, and a sweep would delete it.
        if has_objects && !has_database {
            return Err(StoreError::DatabaseLost(database));
        }
        for root in &roots {
            Objects::remove_half_written(root).map_err(folder_error(root))?;
        }
        manifest::remove_half_written(&manifests).map_err(folder_error(&manifests))?;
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
        let manifests = Manifests::open(manifests, &key).map_err(folder_error(data))?;
        let store = Self {
            db,
            chunks: Arc::new(chunks),
            pages: Arc::new(pages),
            manifests: Arc::new(manifests),
            key,
            work: Arc::new(Semaphore::new(MAX_WORK)),
            searches: Semaphore::new(MAX_SEARCHES),
            device_work: std::sync::Mutex::default(),
            lists: std::sync::Mutex::default(),
            counted_up_to: std::sync::Mutex::default(),
            reserve: DISK_RESERVE,
            gate: Arc::default(),
            waiting_runs: Arc::default(),
            locks,
        };
        store.drop_gone().await?;
        match store.adopt_unknown().await {
            Err(error @ (StoreError::ManifestDamaged(_) | StoreError::Conflict(_))) => {
                eprintln!("error: no space comes back until this is solved: {error}");
            }
            adopted => adopted?,
        }
        Ok(store)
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

    /// Encrypts what names files but lies in the database, with a key for this purpose.
    pub fn seal(&self, purpose: &str) -> Seal {
        Seal::new(&self.key, purpose)
    }

    fn lists(&self) -> std::sync::MutexGuard<'_, HashMap<i64, RunList>> {
        self.lists.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A key for signing what the server hands out, such as the cookie of a known browser.
    pub fn mac_key(&self, purpose: &str) -> Zeroizing<[u8; 32]> {
        self.key.derive(&format!("{purpose}-mac"))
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

    /// Registers a run and finds what it builds upon. A sweep in progress stops for it. `after` is
    /// the run that broke off and is tried again.
    pub async fn start_run(
        &self,
        new: NewRun,
        after: Option<i64>,
    ) -> Result<StartedRun, StoreError> {
        let _waiting = Waiting::new(&self.waiting_runs);
        let _gate = self.gate.lock().await;
        let run = self.db.insert_run(new, after).await?;
        let list = RunList {
            job: new.job,
            paths: run
                .paths
                .iter()
                .map(|path| with_upper_drive(path))
                .collect(),
            next_page: 0,
            last: None,
            image: run.image.then(ImageList::default),
        };
        let mut lists = self.lists();
        // One run per job: an earlier one is over.
        lists.retain(|_, other| other.job != new.job);
        lists.insert(run.run, list);
        drop(lists);
        Ok(StartedRun {
            run_id: run.run,
            kind: run.kind,
            baseline: run.baseline,
            resumes: run.resumes,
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
        let (chunks, reserve) = (self.chunks.clone(), self.reserve);
        blocking(move || {
            let _turn = turn;
            let mut missing = Vec::new();
            for ((id, name), known) in ids.into_iter().zip(names).zip(known) {
                let there = match known {
                    None => false,
                    Some(_) if !read => chunks.contains(&name).unwrap_or(false),
                    Some(len) => match chunks.check(&name, reserve) {
                        Ok(bytes) => bytes == chunks.mask(&name, len) as usize,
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
        // Only what the device has sent itself may it find there.
        let short = self.chunks.name_of(&id).short();
        let sent = match self.db.known_chunks(of.device, &[short]).await?[..] {
            [Some(_)] => Sent::Before,
            _ => Sent::First,
        };
        let (chunks, reserve) = (self.chunks.clone(), self.reserve);
        let turn = self.turn(of.device).await?;
        let (name, stored) = blocking(move || {
            let _turn = turn;
            Ok(chunks.put(&id, &plain, reserve, sent)?)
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

    /// A chunk for a device, in its turn. Whether it may have it is for the caller to know.
    pub async fn chunk_for(&self, device: i64, id: ChunkId) -> Result<Vec<u8>, StoreError> {
        let turn = self.turn(device).await?;
        let chunks = self.chunks.clone();
        blocking(move || {
            let _turn = turn;
            Ok(chunks.get(&chunks.name_of(&id))?)
        })
        .await
    }

    /// The names of chunks, and whether the device has sent each one, with this length.
    async fn sent(
        &self,
        device: i64,
        refs: &[ChunkRef],
    ) -> Result<(Vec<ObjectName>, Vec<bool>), StoreError> {
        let names: Vec<_> = refs
            .iter()
            .map(|chunk| self.chunks.name_of(&chunk.id))
            .collect();
        let shorts: Vec<_> = names.iter().map(ObjectName::short).collect();
        let known = self.db.known_chunks(device, &shorts).await?;
        let asked = refs.iter().zip(&names).zip(known);
        let sent = asked.map(|((chunk, name), len)| len == Some(self.chunks.mask(name, chunk.len)));
        let sent = sent.collect();
        Ok((names, sent))
    }

    /// Stores one page of a run's file list, one after the other. Every chunk it names must be
    /// there.
    pub async fn put_page(
        &self,
        of: RunOf,
        page: u32,
        entries: Vec<Entry>,
    ) -> Result<(), StoreError> {
        self.db.running(of).await?;
        entries.iter().try_for_each(Entry::validate)?;
        // An empty one would say nothing and only be in the way of whoever looks for a path.
        if entries.is_empty() || page >= MAX_PAGES {
            return Err(StoreError::PageLimits);
        }
        let last = {
            let lists = self.lists();
            let list = lists.get(&of.run).ok_or(StoreError::NotRunning(of.run))?;
            if list.image.is_some() {
                return Err(StoreError::WrongList);
            }
            if page > list.next_page {
                return Err(StoreError::PagesMissing(of.run));
            }
            list.check(page, &entries)?
        };
        let mut refs: Vec<ChunkRef> = Vec::new();
        for entry in &entries {
            if let EntryKind::File { chunks, .. } = &entry.kind {
                refs.extend(chunks);
            }
        }
        // Retention goes by this, never by what the device says it has.
        let files = count_files(&entries);
        if entries.len() > MAX_PAGE_ENTRIES || (entries.len() > 1 && refs.len() > MAX_PAGE_CHUNKS) {
            return Err(StoreError::PageLimits);
        }
        let turn = self.turn(of.device).await?;
        let (names, sent) = self.sent(of.device, &refs).await?;
        if sent.contains(&false) {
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
        self.db.insert_page(of, page, &name, files).await?;
        if let Some(list) = self.lists().get_mut(&of.run) {
            if list.next_page == page {
                list.next_page += 1;
                list.last = last;
            }
        }
        Ok(())
    }

    /// Stores one page of the block list of a running image, one after the other. Every chunk it
    /// names must be there, sent by this device, and have the length of its block.
    pub async fn put_image_page(&self, of: RunOf, page: ImagePage) -> Result<(), StoreError> {
        self.db.running(of).await?;
        page.validate()?;
        if page.page >= MAX_PAGES {
            return Err(StoreError::PageLimits);
        }
        {
            let lists = self.lists();
            let list = lists.get(&of.run).ok_or(StoreError::NotRunning(of.run))?;
            let image = list.image.as_ref().ok_or(StoreError::WrongList)?;
            if page.page > list.next_page {
                return Err(StoreError::PagesMissing(of.run));
            }
            image.check(&page, page.page == list.next_page)?;
        }
        let refs = page.chunk_refs();
        let turn = self.turn(of.device).await?;
        let (names, sent) = self.sent(of.device, &refs).await?;
        if sent.contains(&false) {
            return Err(StoreError::ChunksMissing);
        }
        let (chunks, pages, reserve) = (self.chunks.clone(), self.pages.clone(), self.reserve);
        let (number, blocks) = (
            page.page,
            u32::try_from(page.blocks.len()).unwrap_or(u32::MAX),
        );
        let (first, count) = (page.first, page.blocks.len() as u64);
        let parts = page.parts.clone();
        let name = blocking(move || {
            let _turn = turn;
            for name in &names {
                if !chunks.contains(name).map_err(ObjectError::Io)? {
                    return Err(StoreError::ChunksMissing);
                }
            }
            put_json(&pages, &page, reserve)
        })
        .await?;
        // Retention counts the blocks as it counts the files of a file list.
        self.db.insert_page(of, number, &name, blocks).await?;
        let mut lists = self.lists();
        if let Some(list) = lists.get_mut(&of.run) {
            if list.next_page == number {
                list.next_page += 1;
                if let Some(image) = list.image.as_mut() {
                    image.parts.get_or_insert(parts);
                    image.next_block = first + count;
                }
            }
        }
        Ok(())
    }

    /// Takes the sign of life down and tells whether the admin wants the run to end.
    pub async fn progress(&self, of: RunOf, stats: &RunStats) -> Result<bool, StoreError> {
        self.db.progress(of, &stats.clone().limited()).await
    }

    pub async fn cancel_run(&self, run: i64) -> Result<(), StoreError> {
        self.db.cancel(run).await
    }

    /// Ends the runs without a sign of life since `before_ms` and names them.
    pub async fn fail_runs(&self, before_ms: i64) -> Result<Vec<i64>, StoreError> {
        let failed = self.db.fail_runs(before_ms).await?;
        self.lists().retain(|run, _| !failed.contains(run));
        Ok(failed)
    }

    /// Forgets how far the runs got that broke off before `before_ms`. The space comes back with
    /// the next [`Store::sweep`].
    pub async fn forget_broken(&self, before_ms: i64) -> Result<(), StoreError> {
        self.db.forget_broken(before_ms).await
    }

    /// One page of a snapshot's file list, `None` after the last one.
    pub async fn page(&self, snapshot: i64, page: u32) -> Result<Option<Vec<Entry>>, StoreError> {
        match self.db.page(snapshot, page).await? {
            Some(name) => Ok(Some(self.read_page(snapshot, name).await?)),
            None => Ok(None),
        }
    }

    /// As [`Store::page`], for a device in its turn.
    pub async fn page_for(
        &self,
        device: i64,
        snapshot: i64,
        page: u32,
    ) -> Result<Option<Vec<Entry>>, StoreError> {
        let turn = self.turn(device).await?;
        let Some(name) = self.db.page(snapshot, page).await? else {
            return Ok(None);
        };
        let pages = self.pages.clone();
        blocking(move || {
            let _turn = turn;
            read_page(&pages, snapshot, name).map(Some)
        })
        .await
    }

    /// One page of the block list of an image snapshot, `None` after the last one.
    pub async fn image_page(
        &self,
        snapshot: i64,
        page: u32,
    ) -> Result<Option<ImagePage>, StoreError> {
        let Some(name) = self.db.page(snapshot, page).await? else {
            return Ok(None);
        };
        match self.read_listing(snapshot, name).await? {
            Listing::Image(page) => Ok(Some(page)),
            Listing::Files(_) => Err(StoreError::WrongList),
        }
    }

    /// As [`Store::image_page`], for a device in its turn.
    pub async fn image_page_for(
        &self,
        device: i64,
        snapshot: i64,
        page: u32,
    ) -> Result<Option<ImagePage>, StoreError> {
        let turn = self.turn(device).await?;
        let Some(name) = self.db.page(snapshot, page).await? else {
            return Ok(None);
        };
        let pages = self.pages.clone();
        let listing = blocking(move || {
            let _turn = turn;
            read_listing(&pages, snapshot, name)
        })
        .await?;
        match listing {
            Listing::Image(page) => Ok(Some(page)),
            Listing::Files(_) => Err(StoreError::WrongList),
        }
    }

    async fn read_page(&self, snapshot: i64, name: ObjectName) -> Result<Vec<Entry>, StoreError> {
        let pages = self.pages.clone();
        self.work(move || read_page(&pages, snapshot, name)).await
    }

    /// A page of either kind, for what only needs the chunks it names.
    async fn read_listing(&self, snapshot: i64, name: ObjectName) -> Result<Listing, StoreError> {
        let pages = self.pages.clone();
        self.work(move || read_listing(&pages, snapshot, name))
            .await
    }

    /// Ends a run. A snapshot must have all its pages. The same end again is fine.
    pub async fn finish_run(&self, of: RunOf, mut end: FinishRun) -> Result<(), StoreError> {
        end.stats = end.stats.limited();
        if end.state == RunState::Running {
            return Err(StoreError::NotAnEnd);
        }
        self.db.ending(of, end.state).await?;
        // A snapshot of an image names every block of it.
        let gaps = self
            .lists()
            .get(&of.run)
            .and_then(|list| list.image.as_ref())
            .is_some_and(|image| !image.complete());
        if gaps && end.state.has_snapshot() {
            return Err(StoreError::PagesMissing(of.run));
        }
        // Never a success that hides something.
        let hides = !end.warnings.is_empty() || end.stats.files_skipped > 0;
        if end.state == RunState::Succeeded && hides {
            end.state = RunState::Warnings;
        }
        let report = Report::new(std::mem::take(&mut end.warnings), end.message.take());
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
                        Err(StoreError::Object(ObjectError::Full(_) | ObjectError::NoSpace)) => {
                            put_json(&pages, &Report::new(Vec::new(), report.message), 0)
                        }
                        stored => stored,
                    }
                })
                .await?,
            )
        };
        self.db
            .finish_run(of, &end, report.as_ref(), &self.manifests)
            .await?;
        self.lists().remove(&of.run);
        Ok(())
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

    /// What chunks and file lists take on the disk. Looks at every file of the store, or gives up
    /// with `None` once `stop` says so.
    pub async fn stored_bytes(
        &self,
        stop: impl Fn() -> bool + Send + 'static,
    ) -> Result<Option<u64>, StoreError> {
        let (chunks, pages) = (self.chunks.clone(), self.pages.clone());
        blocking(move || {
            let total = || {
                let Some(chunks) = chunks.total_bytes(&stop)? else {
                    return Ok(None);
                };
                Ok(pages.total_bytes(&stop)?.map(|pages| chunks + pages))
            };
            Ok(total().map_err(ObjectError::Io)?)
        })
        .await
    }

    /// Makes the database full as it is now, or lifts that again. For tests only: SQLite keeps
    /// the limit per connection, so every connection is taken and given back.
    #[cfg(feature = "faults")]
    pub async fn fill_database(&self, full: bool) -> Result<(), StoreError> {
        for pool in [&self.db.pool, &self.db.quick] {
            let mut connections = Vec::new();
            for _ in 0..pool.options().get_max_connections() {
                let mut connection = pool.acquire().await?;
                let pages: i64 = match full {
                    true => {
                        sqlx::query_scalar("PRAGMA page_count")
                            .fetch_one(&mut *connection)
                            .await?
                    }
                    // SQLite's default.
                    false => 4_294_967_294,
                };
                // A number the database gave, or a constant; a pragma takes no parameter.
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "PRAGMA max_page_count = {pages}"
                )))
                .execute(&mut *connection)
                .await?;
                connections.push(connection);
            }
        }
        Ok(())
    }

    pub async fn free_bytes(&self) -> Result<u64, StoreError> {
        let chunks = self.chunks.clone();
        blocking(move || Ok(chunks.free_bytes().map_err(ObjectError::Io)?)).await
    }

    /// Forgets a snapshot. Its space comes back with the next [`Store::sweep`].
    pub async fn delete_snapshot(&self, snapshot: i64) -> Result<(), StoreError> {
        self.db.delete_snapshot(snapshot).await
    }
}

/// `SQLITE_FULL`: the disk, or the largest size the database may have, is reached.
fn is_database_full(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(error) => error.code().as_deref() == Some("13"),
        sqlx::Error::Io(error) => files::is_full(error),
        _ => false,
    }
}

/// The files of a page, which retention goes by. Folders and links do not count.
fn count_files(entries: &[Entry]) -> u32 {
    let files = entries
        .iter()
        .filter(|entry| matches!(entry.kind, EntryKind::File { .. }));
    u32::try_from(files.count()).unwrap_or(u32::MAX)
}

/// A stored page: the entries of a file list, or the blocks of an image.
enum Listing {
    Files(Vec<Entry>),
    Image(ImagePage),
}

impl Listing {
    /// The chunks it names, each with its length.
    fn refs(self) -> Vec<ChunkRef> {
        match self {
            Self::Files(entries) => entries
                .into_iter()
                .filter_map(|entry| match entry.kind {
                    EntryKind::File { chunks, .. } => Some(chunks),
                    EntryKind::Directory | EntryKind::Symlink { .. } => None,
                })
                .flatten()
                .collect(),
            Self::Image(page) => page.chunk_refs(),
        }
    }

    /// What retention counts: files, or the blocks of an image.
    fn count(&self) -> u32 {
        match self {
            Self::Files(entries) => count_files(entries),
            Self::Image(page) => u32::try_from(page.blocks.len()).unwrap_or(u32::MAX),
        }
    }
}

fn read_listing(pages: &Objects, snapshot: i64, name: ObjectName) -> Result<Listing, StoreError> {
    let read = || {
        let plain = pages.get(&name)?;
        // A file list is a JSON array and a block list an object: look before parsing, so that
        // neither is first read into a form of its own.
        let first = plain.iter().find(|byte| !byte.is_ascii_whitespace());
        let listing = match first {
            Some(b'[') => serde_json::from_slice(&plain).map(Listing::Files),
            Some(b'{') => serde_json::from_slice(&plain).map(Listing::Image),
            _ => return Err(ObjectError::Damaged(name)),
        };
        listing.map_err(|_| ObjectError::Damaged(name))
    };
    read().map_err(|source| StoreError::FileList { snapshot, source })
}

/// The entries of a file list. An image has none.
fn read_page(pages: &Objects, snapshot: i64, name: ObjectName) -> Result<Vec<Entry>, StoreError> {
    match read_listing(pages, snapshot, name)? {
        Listing::Files(entries) => Ok(entries),
        Listing::Image(_) => Err(StoreError::ImageSnapshot(snapshot)),
    }
}

fn put_json(
    pages: &Objects,
    value: &impl Serialize,
    reserve: u64,
) -> Result<ObjectName, StoreError> {
    let plain = serde_json::to_vec(value).map_err(|error| ObjectError::Io(error.into()))?;
    // Looked at when there: nobody guesses a whole page of another device, as one could a file.
    Ok(pages
        .put(&ChunkId::of(&plain), &plain, reserve, Sent::Before)?
        .0)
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
