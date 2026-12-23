//! Where the copy lies: a folder or a bucket.

use std::io;

use hangar_backup_protocol::watch::CopyError;

use super::failure::Failure;
use super::marker::Marker;
use super::s3::Bucket;
use crate::store::copying::{self, CopyFolder, Listing};

const MARKER: &str = "hangar-backup-copy.json";
const MAX_MARKER_BYTES: usize = 4096;

/// Where the copy lies.
pub(super) enum Place {
    Folder { folder: CopyFolder, reserve: u64 },
    Bucket(Bucket),
}

impl Place {
    /// How many files go there at the same time. A bucket is far away, a disk has one head.
    pub(super) fn is_far(&self) -> bool {
        matches!(self, Self::Bucket(_))
    }

    async fn on_disk<T: Send + 'static>(
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> Result<T, Failure> {
        match tokio::task::spawn_blocking(work).await {
            Ok(result) => Ok(result?),
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => Err(Failure::new(CopyError::Failed, "the server stops")),
        }
    }

    /// `None` when it is not there.
    pub(super) async fn get(
        &self,
        path: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>, Failure> {
        match self {
            Self::Bucket(bucket) => bucket.get(path, max_bytes).await,
            Self::Folder { folder, .. } => {
                let (folder, path) = (folder.clone(), path.to_owned());
                Self::on_disk(move || copying::read_file(folder.open()?, &path, max_bytes)).await
            }
        }
    }

    pub(super) async fn put(&self, path: String, bytes: Vec<u8>) -> Result<(), Failure> {
        match self {
            Self::Bucket(bucket) => bucket.put(&path, bytes).await,
            Self::Folder { folder, reserve } => {
                let (folder, reserve) = (folder.clone(), *reserve);
                Self::on_disk(move || {
                    // It may be the disk of something else as well, even of the store.
                    let free = folder.free_bytes()?;
                    if free < reserve.saturating_add(bytes.len() as u64) {
                        return Err(io::ErrorKind::StorageFull.into());
                    }
                    copying::write_file(folder.open()?, &path, &bytes)
                })
                .await
            }
        }
    }

    /// Without looking at the room that stays free: deleting begins with it, and it is small.
    pub(super) async fn put_marker(&self, marker: &Marker) -> Result<(), Failure> {
        let bytes = serde_json::to_vec(marker)
            .map_err(|_| Failure::new(CopyError::Failed, "the marker cannot be written"))?;
        match self {
            Self::Bucket(bucket) => bucket.put(MARKER, bytes).await,
            Self::Folder { folder, .. } => {
                let folder = folder.clone();
                Self::on_disk(move || copying::write_file(folder.open()?, MARKER, &bytes)).await
            }
        }
    }

    /// One that is gone already is fine.
    pub(super) async fn remove(&self, path: String) -> Result<(), Failure> {
        match self {
            Self::Bucket(bucket) => bucket.remove(&path).await,
            Self::Folder { folder, .. } => {
                let folder = folder.clone();
                Self::on_disk(move || copying::remove_file(folder.open()?, &path)).await
            }
        }
    }

    pub(super) async fn list(&self) -> Result<Listing, Failure> {
        match self {
            Self::Bucket(bucket) => bucket.list().await,
            Self::Folder { folder, .. } => {
                let folder = folder.clone();
                Self::on_disk(move || copying::list_folder(&folder.open()?)).await
            }
        }
    }

    pub(super) async fn marker(&self) -> Result<Option<Marker>, Failure> {
        let Some(bytes) = self.get(MARKER, MAX_MARKER_BYTES).await? else {
            return Ok(None);
        };
        // Anything else under this name is somebody's, just not ours.
        let marker = serde_json::from_slice(&bytes).unwrap_or(Marker {
            format: 0,
            key_id: String::new(),
            copy_id: String::new(),
            server_id: String::new(),
            round_id: String::new(),
        });
        Ok(Some(marker))
    }

    /// Whether a copy, or a server's own store, lies there without a marker.
    pub(super) async fn is_taken(&self) -> Result<bool, Failure> {
        match self {
            Self::Bucket(bucket) => Ok(!bucket.is_empty().await?),
            Self::Folder { folder, .. } => {
                let folder = folder.clone();
                Self::on_disk(move || copying::has_store(&folder.open()?)).await
            }
        }
    }

    /// Before the first file. A bucket has no folders.
    pub(super) async fn make_ready(&self) -> Result<(), Failure> {
        let Self::Folder { folder, .. } = self else {
            return Ok(());
        };
        let folder = folder.clone();
        Self::on_disk(move || copying::make_layout(&folder.open()?)).await
    }

    /// That no folder of it is a link. Each step sees to it for the folders it goes through; this
    /// finds the others before anything is written or deleted.
    pub(super) async fn check_folders(&self) -> Result<(), Failure> {
        let Self::Folder { folder, .. } = self else {
            return Ok(());
        };
        let folder = folder.clone();
        Self::on_disk(move || copying::check_layout(&folder.open()?)).await
    }

    /// Removes what a crash left half written.
    pub(super) async fn tidy(&self) -> Result<(), Failure> {
        let Self::Folder { folder, .. } = self else {
            return Ok(());
        };
        let folder = folder.clone();
        Self::on_disk(move || copying::remove_half_written(&folder.open()?)).await
    }
}
