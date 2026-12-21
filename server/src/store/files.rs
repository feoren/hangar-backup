//! Durable files: complete or absent, also after a power failure.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

/// Writes `bytes` to `temporary`, flushes it and moves it to `path`. Both lie on one file system.
pub fn write_durably(temporary: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let write = || {
        let mut file = fs::File::create_new(temporary)?;
        #[cfg(feature = "faults")]
        if let Some(room) = super::faults::room(temporary).filter(|room| *room < bytes.len()) {
            file.write_all(&bytes[..room])?;
            return Err(io::ErrorKind::StorageFull.into());
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temporary, path)
    };
    if let Err(error) = write() {
        // A full disk must not stay full because of the attempt; the next start cleans up too.
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    match path.parent() {
        Some(folder) => sync_folder(folder),
        None => Ok(()),
    }
}

/// Writes a file only this user may read, next to `path` first. Complete or absent.
pub fn write_secret(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_added_extension("new");
    // Left by a crash; opening it again would keep its permissions.
    remove_if_there(&temporary)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    match path.parent() {
        Some(folder) => sync_folder(folder),
        None => Ok(()),
    }
}

/// Makes a new name in `folder` durable. Windows cannot open a folder for this; NTFS keeps names
/// in its journal.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

/// Whether an error says that the disk, or the share of it this user may take, is full.
pub fn is_full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

pub fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
