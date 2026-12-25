//! The store: encrypted chunks and file lists as files, snapshots in SQLite (ADR 0001).
//!
//! Everything lies in the data folder, the master key alone in the config folder. A run stores
//! its chunks first, then the pages that name them, and ends as a snapshot. [`Store::sweep`]
//! deletes what no snapshot names any more.
//!
//! A run that breaks off leaves the pages it has sent: the next one of its job goes on with them,
//! so the sweep spares them until that one is done or they are too old.
//!
//! A run only names chunks its device has sent itself, at some time, and that are there. A sweep
//! may delete beside it: what a run counts on is held until its pages name it ([`held`]). So a
//! snapshot is complete once its pages are.

mod adopt;
mod ballast;
mod browse;
mod check;
mod compare;
mod concerns;
pub mod copying;
mod cover;
mod db;
mod earlier;
mod error;
#[cfg(feature = "faults")]
pub mod faults;
pub(crate) mod files;
pub(crate) mod folder;
mod held;
mod intake;
mod keep;
mod key;
mod large;
mod lists;
mod lock;
mod manifest;
mod objects;
mod reading;
mod report;
mod retention;
mod runs;
mod safeguards;
mod sample;
mod scope;
mod seal;
mod seek;
mod short_names;
mod sweep;
mod tally;
mod turns;
mod usage;
mod versions;
mod walk;
mod working;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError};
use std::{fs, io};

use hangar_backup_protocol::agent::MAX_PAGE_BYTES;
use hangar_backup_protocol::MAX_CHUNK_BYTES;
use sqlx::SqlitePool;
use tokio::sync::{Mutex, OwnedMutexGuard, Semaphore};
use zeroize::Zeroizing;

use crate::clock::now_ms;
use crate::secret::is_same;
pub use adopt::Rebuilt;
pub use ballast::BALLAST_BYTES;
pub use browse::{Found, Search, SEARCH_PAGES};
pub use check::{Damage, ListKind};
pub use compare::Difference;
pub(crate) use concerns::still_stands;
use db::Db;
use error::folder_error;
pub use error::StoreError;
use keep::note_deleted;
use key::MasterKey;
pub use key::{KeyError, KEY_FILE};
use lists::{with_upper_drive, RunList};
pub use lock::{Going, LockClock};
use manifest::Manifests;
use objects::Objects;
pub use objects::{ObjectError, ObjectKind, ObjectName, Removed, Stored};
use reading::{count_files, parse_listing, read_listing, read_page};
pub use report::{shortened, sound, Report};
use runs::{forget_snapshot, GivenUp};
pub(crate) use runs::{is_detached, is_over_quota, use_holds};
pub use runs::{NewRun, RunOf};
use safeguards::SafeguardsFile;
pub use seal::{Seal, SealError};
pub use short_names::{ShortNames, SortedNames};
pub use sweep::{Sweep, Swept};
use turns::blocking;
pub use usage::Unmeasured;
pub use walk::{Case, Walk};

const DATABASE_FILE: &str = "hangar-backup.db";
const LOCK_FILE: &str = "hangar-backup.lock";
const CHUNKS: &str = "chunks";
const PAGES: &str = "pages";
const MANIFESTS: &str = "manifests";
/// Searches through file lists at the same time: each reads many pages, and the matching runs on
/// an async thread, which a few of them leave to everything else.
const MAX_SEARCHES: usize = 3;
/// Encryption, compression and the disk at the same time; more wait. It bounds the memory too.
const MAX_WORK: usize = 4;
/// Backups stop before the disk is full: SQLite needs space even to open its database, and
/// without it nobody could delete anything.
const DISK_RESERVE: u64 = 1024 * 1024 * 1024;

pub struct Store {
    db: Db,
    chunks: Arc<Objects>,
    pages: Arc<Objects>,
    manifests: Arc<Manifests>,
    key: MasterKey,
    lock_clock: Arc<LockClock>,
    safeguards: Arc<SafeguardsFile>,
    /// Held while a run is registered and during a whole sweep: which runs there are must not change
    /// under it.
    gate: Arc<Mutex<()>>,
    /// Held by whoever has the names of all chunks in memory, the sweep or the second copy: together
    /// they would not fit. Never waited for with `gate` in hand, or backups would wait too.
    names: Arc<Mutex<()>>,
    /// Runs that wait for the gate. A sweep gives way to them.
    waiting_runs: Arc<AtomicUsize>,
    /// Sweeps that got as far as deleting.
    deletions: AtomicU64,
    work: Arc<Semaphore>,
    /// Searches that read the file list at the same time; the rest wait.
    searches: Semaphore,
    /// What each search over all backups of a device has told already.
    told: std::sync::Mutex<seek::Sessions>,
    /// What takes most room in the backups somebody looked at last.
    sums: std::sync::Mutex<large::Kept>,
    turns: turns::Turns,
    /// The writes of small chunks, see [`turns::MAX_SMALL_WRITES`].
    small_turns: turns::Turns,
    /// How far the file list of each running run is. Only in memory, because it names files; a run
    /// ends with the server anyway.
    lists: std::sync::Mutex<HashMap<i64, RunList>>,
    /// What the running runs count on that no snapshot names yet.
    held: Arc<held::Held>,
    /// The name of the last page that retention tried to count; the next round goes on after it,
    /// so that pages that cannot be read do not hold up the others. Empty: from the start.
    counted_up_to: std::sync::Mutex<Vec<u8>>,
    /// Backups whose comparison waits because the disk did not read.
    compare_later: std::sync::Mutex<HashMap<i64, compare::PutOff>>,
    reserve: u64,
    data: PathBuf,
    /// How much room is kept back for a full disk, see [`ballast`]. 0: none is made.
    ballast: u64,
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
        // Before the database, which cannot be opened on a disk with no byte left.
        release_ballast_of(data, BALLAST_BYTES);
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
        db.fail_runs(i64::MAX, GivenUp::ServerStopped).await?;
        db.skip_used_ids(now_ms()).await?;
        let lock_clock = LockClock::open(&db.pool, now_ms()).await?;
        let safeguards = SafeguardsFile::new(data, &key);
        let [chunks, pages] = roots;
        let chunks = Objects::open(chunks, &key, "chunk", MAX_CHUNK_BYTES as usize)
            .map_err(folder_error(data))?;
        let pages =
            Objects::open(pages, &key, "page", MAX_PAGE_BYTES).map_err(folder_error(data))?;
        let manifests = Manifests::open(manifests, &key).map_err(folder_error(data))?;
        let work = Arc::new(Semaphore::new(MAX_WORK));
        let store = Self {
            db,
            chunks: Arc::new(chunks),
            pages: Arc::new(pages),
            manifests: Arc::new(manifests),
            key,
            lock_clock: Arc::new(lock_clock),
            safeguards: Arc::new(safeguards),
            turns: turns::Turns::new(work.clone(), turns::MAX_WORK_PER_DEVICE),
            small_turns: turns::Turns::new(
                Arc::new(Semaphore::new(turns::MAX_SMALL_WRITES)),
                turns::MAX_SMALL_WRITES_PER_DEVICE,
            ),
            work,
            searches: Semaphore::new(MAX_SEARCHES),
            told: std::sync::Mutex::default(),
            sums: std::sync::Mutex::default(),
            lists: std::sync::Mutex::default(),
            held: Arc::default(),
            counted_up_to: std::sync::Mutex::default(),
            compare_later: std::sync::Mutex::default(),
            reserve: DISK_RESERVE,
            data: data.to_owned(),
            ballast: 0,
            gate: Arc::default(),
            names: Arc::default(),
            waiting_runs: Arc::default(),
            deletions: AtomicU64::default(),
            locks,
        };
        store.drop_gone().await?;
        match store.adopt_unknown().await {
            Err(error @ (StoreError::ManifestDamaged(_) | StoreError::Conflict(_))) => {
                eprintln!("error: no space comes back until this is solved: {error}");
            }
            adopted => drop(adopted?),
        }
        // After that, so that it also reaches a device that was just taken in.
        let clock_ms = store.lock_clock.now_ms();
        store
            .db
            .apply_safeguards(&store.safeguards, clock_ms)
            .await?;
        Ok(store)
    }

    /// Stops a sweep and writes the database's journal back; nothing is lost without it, as long as
    /// nobody takes the database away from its journal.
    pub async fn close(self) {
        // Never taken back: for the sweep a run waits from now on.
        self.waiting_runs.fetch_add(1, Ordering::SeqCst);
        if let Err(error) = self.db.close().await {
            eprintln!("warning: a part of the database is still in its journal: {error}");
        }
    }

    /// The database, for what is not a backup: admin, sessions, devices.
    pub fn pool(&self) -> SqlitePool {
        self.db.pool.clone()
    }

    /// Encrypts what names files but lies in the database, with a key for this purpose.
    pub fn seal(&self, purpose: &str) -> Seal {
        Seal::new(&self.key, purpose)
    }

    /// Waits until nobody else has the names of all chunks in memory. The sweep does not wait but
    /// comes again later.
    pub async fn all_names(&self) -> OwnedMutexGuard<()> {
        self.names.clone().lock_owned().await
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

    /// Whether this is the recovery key, however it is spelled. Compares in a time that tells nothing.
    pub fn is_recovery_key(&self, text: &str) -> bool {
        MasterKey::from_recovery_key(text).is_some_and(|key| is_same(&key.id(), &self.key.id()))
    }

    /// Bytes that stay free on the disk.
    pub fn set_reserve(&mut self, bytes: u64) {
        self.reserve = bytes;
    }

    /// Keeps this much room back for a full disk, [`BALLAST_BYTES`] in the server. Made by
    /// [`Store::keep_ballast`].
    pub fn set_ballast(&mut self, bytes: u64) {
        self.ballast = bytes;
    }

    /// Frees the room that was kept back, if the disk has next to none left: then the database
    /// can write again, so that the admin can sign in and delete.
    pub fn release_ballast(&self) {
        release_ballast_of(&self.data, self.ballast);
    }

    /// Makes the room again that was freed, once the disk can spare it.
    pub async fn keep_ballast(&self) {
        let (data, size) = (self.data.clone(), self.ballast);
        let kept = blocking(move || ballast::keep(&data, size).map_err(folder_error(&data)));
        if let Err(error) = kept.await {
            eprintln!("warning: no room is kept back for a full disk: {error}");
        }
    }

    /// What a backup has to leave free. Room that was freed for the database and for deleting is
    /// not there for backups either.
    fn backup_reserve(&self) -> u64 {
        match self.ballast > 0 && !ballast::is_there(&self.data) {
            true => self.reserve.saturating_add(self.ballast),
            false => self.reserve,
        }
    }

    /// The clock of the lock period, for whoever deletes backups with their job or device.
    pub fn lock_clock(&self) -> Arc<LockClock> {
        self.lock_clock.clone()
    }

    /// Forgets a snapshot; the run stays in the history. Its space comes back with the next
    /// [`Store::sweep`]. Not while a device restores from it.
    pub async fn delete_snapshot(&self, snapshot: i64) -> Result<(), StoreError> {
        self.release_ballast();
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        forget_snapshot(&mut tx, &self.lock_clock, snapshot).await?;
        note_deleted(&mut tx, &[snapshot]).await?;
        tx.commit().await?;
        Ok(())
    }
}

fn release_ballast_of(data: &Path, size: u64) {
    match ballast::release(data, size) {
        Ok(false) => {}
        Ok(true) => eprintln!(
            "error: the disk of the backups is full; the room the server had kept back is free \
             now, so that you can sign in and delete backups. Nothing new is stored until there \
             is more room."
        ),
        Err(error) => eprintln!("warning: the room kept back cannot be freed: {error}"),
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
