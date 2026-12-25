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
        replace(temporary, path)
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
    replace(&temporary, path)?;
    match path.parent() {
        Some(folder) => sync_folder(folder),
        None => Ok(()),
    }
}

/// Moves `from` over `to`.
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| fs::rename(from, to))
}

/// Opens a file for reading that another thread may replace at this moment.
pub fn open(path: &Path) -> io::Result<fs::File> {
    patiently(|| fs::File::open(path))
}

/// What the system says of a file that another thread may replace at this moment.
pub fn metadata(path: &Path) -> io::Result<fs::Metadata> {
    patiently(|| fs::metadata(path))
}

/// Windows refuses for a moment what concerns a file that is being replaced, or that a virus scanner
/// has open: up to half a second of patience, then it is an error.
#[cfg(windows)]
fn patiently<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(5);
    let begin = std::time::Instant::now();
    loop {
        match act() {
            Err(error) if is_in_use(&error) && begin.elapsed().as_millis() < 500 => {
                std::thread::sleep(PAUSE);
            }
            done => return done,
        }
    }
}

#[cfg(not(windows))]
fn patiently<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    act()
}

/// Access denied, sharing violation: Windows names both when somebody has the file open.
#[cfg(windows)]
fn is_in_use(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32))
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

/// Files the rest of the system can still make when the store takes no more: a file system can run out of
/// them long before its bytes do, when the files are tiny.
#[cfg(any(unix, test))]
const FILES_RESERVE: u64 = 10_000;

/// Whether the file system can take many more files. Those without a fixed number always can.
pub fn has_room_for_files(folder: &Path) -> io::Result<bool> {
    #[cfg(feature = "faults")]
    if super::faults::lacks_files(folder) {
        return Ok(false);
    }
    can_make_files(folder)
}

#[cfg(unix)]
fn can_make_files(folder: &Path) -> io::Result<bool> {
    let disk = rustix::fs::statvfs(folder)?;
    Ok(is_room_for_files(disk.f_files, disk.f_favail))
}

/// NTFS makes the entries of its files as it needs them.
#[cfg(not(unix))]
fn can_make_files(_: &Path) -> io::Result<bool> {
    Ok(true)
}

/// 0 of `total` means that nobody counts them. A small file system keeps a hundredth.
#[cfg(any(unix, test))]
fn is_room_for_files(total: u64, free: u64) -> bool {
    total == 0 || free > FILES_RESERVE.min(total / 100)
}

pub fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn a_file_system_that_counts_its_files_keeps_some() {
        assert!(is_room_for_files(0, 0), "btrfs counts none");
        assert!(is_room_for_files(10_000_000, 10_001));
        assert!(!is_room_for_files(10_000_000, 10_000));
        assert!(is_room_for_files(1000, 11));
        assert!(!is_room_for_files(1000, 10));
    }

    /// As a virus scanner does it: open for a moment, and nobody may replace the file meanwhile.
    #[cfg(windows)]
    #[test]
    fn a_file_somebody_has_open_for_a_moment_is_replaced_after_it() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp")
            .join(format!("held-file-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("file");
        write_durably(&folder.join("first"), &path, b"old").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                drop(held);
            });
            write_durably(&folder.join("second"), &path, b"new").unwrap();
        });
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Two devices send the same chunk in the same moment, while a third reads it.
    #[test]
    fn many_write_and_read_the_same_file_at_once() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp")
            .join(format!("same-file-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("file");
        write_durably(&folder.join("first"), &path, b"content").unwrap();
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let (folder, path) = (&folder, &path);
                scope.spawn(move || {
                    for round in 0..100 {
                        let temporary = folder.join(format!("{writer}-{round}"));
                        write_durably(&temporary, path, b"content").unwrap();
                    }
                });
                scope.spawn(move || {
                    for _ in 0..500 {
                        let mut read = Vec::new();
                        open(path).unwrap().read_to_end(&mut read).unwrap();
                        assert_eq!(read, b"content");
                    }
                });
            }
        });
        fs::remove_dir_all(&folder).unwrap();
    }
}
