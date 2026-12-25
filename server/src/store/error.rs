//! What can go wrong with the store.

use std::io;
use std::path::{Path, PathBuf};

use hangar_backup_protocol::image::ImageError;
use hangar_backup_protocol::PathError;

use super::{files, KeyError, ObjectError};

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
    #[error("the database could not be written back into its file; try again")]
    NotWritten,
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
    #[error("the backups of this device need more than its limit")]
    Quota,
    #[error("this device started too many backups within an hour")]
    TooManyRuns,
    #[error("the files of this job are still being restored to the device")]
    RestoringFiles,
    #[error("the backups of the device are paused")]
    Paused,
    #[error("{0} is not a snapshot")]
    NoSnapshot(i64),
    #[error("there is no such warning {0}")]
    NoConcern(i64),
    #[error("a device restores from snapshot {0}")]
    Restoring(i64),
    #[error("the admin keeps snapshot {0}; it can go once that mark is taken off")]
    Kept(i64),
    #[error("snapshot {id} is locked; nobody can delete it yet")]
    Locked {
        id: i64,
        /// Seconds since 1970.
        until: i64,
    },
    #[error("a lock period has 1 to 365 days")]
    LockDays,
    #[error("a longer lock period needs the password")]
    LockUnconfirmed,
    #[error("there is no device {0}")]
    NoDevice(i64),
    #[error("the reason to keep a snapshot has 1 to 100 characters")]
    KeepLabel,
    #[error("at most 1000 snapshots are deleted at once")]
    TooManyIds,
    #[error("no file with content that can be tried was found among the parts of the list that were looked at")]
    NothingToTry,
    #[error("the snapshot has no such file or folder")]
    NotListed,
    #[error("the export: {0}")]
    Export(#[from] hangar_backup_export::SealError),
    /// Whoever asked signed out in the meantime, or may no longer see the backup.
    #[error("the backup is no longer open to whoever asked for it")]
    Withdrawn,
    #[error("two backups of one job are compared, the older one first")]
    NotComparable,
    #[error("this is the backup of an image and has no files")]
    NoFiles,
    #[error("this is not where a search goes on")]
    Cursor,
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
    #[error("a file is cut into parts that are too small")]
    Crumbs,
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

    /// Whether something stored is damaged or gone: asking again does not help.
    pub fn is_damage(&self) -> bool {
        matches!(
            self,
            Self::Object(ObjectError::Damaged(_) | ObjectError::Missing(_))
                | Self::FileList {
                    source: ObjectError::Damaged(_) | ObjectError::Missing(_),
                    ..
                }
        )
    }

    /// The same, and content that is not what its name or its list says.
    pub fn is_unreadable(&self) -> bool {
        self.is_damage()
            || matches!(
                self,
                Self::Object(ObjectError::Mismatch)
                    | Self::FileList {
                        source: ObjectError::Mismatch,
                        ..
                    }
            )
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

/// `SQLITE_FULL`: the disk, or the largest size the database may have, is reached.
fn is_database_full(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Database(error) => error.code().as_deref() == Some("13"),
        sqlx::Error::Io(error) => files::is_full(error),
        _ => false,
    }
}

pub(super) fn folder_error(path: &Path) -> impl Fn(io::Error) -> StoreError + '_ {
    move |source| StoreError::Folder {
        path: path.into(),
        source,
    }
}
