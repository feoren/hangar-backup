//! Durable files: complete or absent, also after a power failure.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

/// Writes `bytes` to `temporary`, flushes it and moves it to `path`. Both lie on one file system.
pub fn write_durably(temporary: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let write = || {
        let mut file = fs::File::create_new(temporary)?;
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

/// Makes a new name in `folder` durable. Windows cannot open a folder for this; NTFS keeps names
/// in its journal.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

pub fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
