//! What outlives the program but not the computer's power: the session, and how far a disk is
//! written. In `/run`, which is memory, readable by root alone.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use hangar_backup_protocol::disk::{DiskId, RescueImage, RESCUE_HALF_BYTES};
use serde::{Deserialize, Serialize};

/// Without `Debug`, for the token.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    pub language: usize,
    pub address: String,
    pub certificate: Option<[u8; RESCUE_HALF_BYTES]>,
    pub token: String,
    pub device_name: String,
    #[serde(default)]
    pub job: Option<Job>,
    /// Disks that were written to and are not complete.
    #[serde(default)]
    pub dirty: Vec<DiskId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub image: RescueImage,
    pub disk: DiskId,
    /// Every block before this one has been written.
    pub block: u64,
}

pub fn load(path: &Path) -> Option<Saved> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Complete or not there.
pub fn save(path: &Path, saved: &Saved) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let temporary = path.with_extension("tmp");
    let _ = fs::remove_file(&temporary);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(&serde_json::to_vec(saved)?)?;
    file.sync_all()?;
    fs::rename(&temporary, path)
}

pub fn forget(path: &Path) {
    let _ = fs::remove_file(path);
}
