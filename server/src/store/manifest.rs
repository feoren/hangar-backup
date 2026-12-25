//! Manifests: one encrypted file per snapshot that says everything the database knows about it, so
//! the list of snapshots is not lost with the database (ADR 0001).
//!
//! A manifest is written before the database calls a run a snapshot, and goes before any file of a
//! deleted snapshot does. So whatever lies in the folder names a snapshot that is complete, also
//! when the database is an older copy that has never heard of it.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::files;
use super::key::MasterKey;
use super::objects::{ObjectError, ObjectName};
use super::runs::object_name;
use super::seal::Seal;
use super::{folder_error, StoreError};

const SUFFIX: &str = ".manifest";
const HALF_WRITTEN: &str = ".manifest.new";
/// Far above any real one: the name of a page takes 67 bytes.
const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SEALED_BYTES: usize = 2 * MAX_BYTES;
/// Beyond it a browser cannot tell two numbers apart. No server ever counts that far.
const MAX_ID: i64 = 1 << 53;

/// Enums are kept as the database spells them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub device: ManifestDevice,
    pub job: ManifestJob,
    pub run: ManifestRun,
    pub pages: Vec<ObjectName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ManifestDevice {
    pub id: i64,
    pub name: String,
    pub platform: String,
    pub os_version: String,
    pub agent_version: String,
    /// Only the hash of the token, as in the database: the device stays connected.
    pub token_hash: Vec<u8>,
    pub enrolled_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ManifestJob {
    pub id: i64,
    /// `JobSettings` as JSON.
    pub settings: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ManifestRun {
    pub id: i64,
    pub kind: String,
    pub started_by: String,
    /// Missing in manifests from before there was such a start.
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub lacks_path: bool,
    pub state: String,
    pub stats: String,
    pub report: Option<Vec<u8>>,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    /// Why the admin keeps it. Missing in manifests from before that could be.
    #[serde(default)]
    pub kept: Option<String>,
    /// What the clock of the lock period said when it was complete. Missing in manifests from before
    /// there was one.
    #[serde(default)]
    pub lock_ms: Option<i64>,
}

/// The folder of the manifests. A file is named by the number of its snapshot, which is also part
/// of its encryption.
pub struct Manifests {
    root: PathBuf,
    seal: Seal,
}

impl Manifests {
    pub fn open(root: PathBuf, key: &MasterKey) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        if let Some(parent) = root.parent() {
            files::sync_folder(parent)?;
        }
        Ok(Self {
            root,
            seal: Seal::new(key, "manifest"),
        })
    }

    #[cfg(feature = "faults")]
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, snapshot: i64) -> PathBuf {
        self.root.join(file_name(snapshot))
    }

    /// Fails without the folder, which was made at the start: an empty mount point must not pass for
    /// a store without backups.
    pub fn ids(&self) -> Result<BTreeSet<i64>, StoreError> {
        fs::read_dir(&self.root)
            .and_then(ids_of)
            .map_err(folder_error(&self.root))
    }

    /// Complete or as it was before, also after a power failure.
    pub fn write(&self, manifest: &Manifest) -> Result<(), StoreError> {
        let id = manifest.run.id;
        let plain = serde_json::to_vec(manifest).map_err(|error| ObjectError::Io(error.into()))?;
        // One that could not be read again would only look like a manifest.
        if plain.len() > MAX_BYTES {
            return Err(StoreError::PageLimits);
        }
        let sealed = self.seal.seal(&id.to_be_bytes(), &plain);
        let sealed = sealed.map_err(ObjectError::from)?;
        let path = self.path(id);
        let temporary = path.with_added_extension("new");
        files::remove_if_there(&temporary)
            .and_then(|()| files::write_durably(&temporary, &path, &sealed))
            .map_err(folder_error(&self.root))
    }

    /// `None` when it is missing, damaged or not the one of this snapshot.
    pub fn read(&self, snapshot: i64) -> Result<Option<Manifest>, StoreError> {
        let sealed = self.sealed(snapshot)?;
        Ok(sealed.and_then(|sealed| self.open_sealed(snapshot, &sealed)))
    }

    /// The same from its bytes, wherever they come from.
    pub fn open_sealed(&self, snapshot: i64, sealed: &[u8]) -> Option<Manifest> {
        self.seal
            .open(&snapshot.to_be_bytes(), sealed, MAX_BYTES)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .filter(|manifest: &Manifest| manifest.run.id == snapshot)
    }

    /// The file as it is, not checked.
    pub fn sealed(&self, snapshot: i64) -> Result<Option<Vec<u8>>, StoreError> {
        let mut sealed = Vec::new();
        let read = files::open(&self.path(snapshot))
            .and_then(|file| file.take(MAX_SEALED_BYTES as u64).read_to_end(&mut sealed));
        match read {
            Ok(_) => Ok(Some(sealed)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(folder_error(&self.root)(error)),
        }
    }

    /// Gone for good once this returns.
    pub fn remove(&self, snapshots: &[i64]) -> Result<(), StoreError> {
        snapshots
            .iter()
            .try_for_each(|snapshot| files::remove_if_there(&self.path(*snapshot)))
            .and_then(|()| files::sync_folder(&self.root))
            .map_err(folder_error(&self.root))
    }
}

/// The snapshots with a manifest below `root`, also without the key. None without the folder.
pub fn ids(root: &Path) -> io::Result<BTreeSet<i64>> {
    match fs::read_dir(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        folder => ids_of(folder?),
    }
}

fn ids_of(folder: fs::ReadDir) -> io::Result<BTreeSet<i64>> {
    let mut ids = BTreeSet::new();
    for file in folder {
        ids.extend(file?.file_name().to_str().and_then(parse_file_name));
    }
    Ok(ids)
}

/// Only as this server writes them; another file is none of ours.
fn read_id(text: &str) -> Option<i64> {
    let id = text.parse::<i64>().ok()?;
    ((1..=MAX_ID).contains(&id) && id.to_string() == text).then_some(id)
}

/// What the manifest of a snapshot is called, and the snapshot of such a name.
pub fn file_name(snapshot: i64) -> String {
    format!("{snapshot}{SUFFIX}")
}

pub fn parse_file_name(name: &str) -> Option<i64> {
    name.strip_suffix(SUFFIX).and_then(read_id)
}

/// Removes what a crash left half written. Works without the key.
pub fn remove_half_written(root: &Path) -> io::Result<()> {
    for path in files_in(root)? {
        let name = path.file_name().and_then(|name| name.to_str());
        if name.is_some_and(is_half_written) && fs::symlink_metadata(&path)?.is_file() {
            files::remove_if_there(&path)?;
        }
    }
    Ok(())
}

pub fn is_half_written(name: &str) -> bool {
    name.strip_suffix(HALF_WRITTEN)
        .is_some_and(|id| read_id(id).is_some())
}

fn files_in(root: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        folder => folder?.map(|file| Ok(file?.path())).collect(),
    }
}

/// What the database says about a snapshot; `None` when the run has none.
pub async fn describe(
    connection: &mut SqliteConnection,
    snapshot: i64,
) -> Result<Option<Manifest>, StoreError> {
    let run: Option<ManifestRun> = sqlx::query_as(
        "SELECT id, kind, started_by, local, connected, lacks_path, state, stats, report,
                started_ms, finished_ms, kept, lock_ms
         FROM runs WHERE id = ? AND has_snapshot = 1",
    )
    .bind(snapshot)
    .fetch_optional(&mut *connection)
    .await?;
    let Some(run) = run else {
        return Ok(None);
    };
    let job: ManifestJob = sqlx::query_as(
        "SELECT id, settings FROM jobs WHERE id = (SELECT job_id FROM runs WHERE id = ?)",
    )
    .bind(snapshot)
    .fetch_one(&mut *connection)
    .await?;
    let device: ManifestDevice = sqlx::query_as(
        "SELECT id, name, platform, os_version, agent_version, token_hash, enrolled_ms
         FROM devices WHERE id = (SELECT device_id FROM runs WHERE id = ?)",
    )
    .bind(snapshot)
    .fetch_one(&mut *connection)
    .await?;
    let pages: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT object FROM run_pages WHERE run_id = ? ORDER BY page")
            .bind(snapshot)
            .fetch_all(&mut *connection)
            .await?;
    let pages = pages.into_iter().map(object_name).collect::<Result<_, _>>();
    Ok(Some(Manifest {
        device,
        job,
        run,
        pages: pages?,
    }))
}
