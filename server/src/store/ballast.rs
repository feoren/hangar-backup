//! Room that is kept back for the day the disk has none left. On a disk with no free byte SQLite
//! cannot even open its database ("database or disk is full"), so nobody could sign in and delete
//! a backup to make room. A file in the data folder holds that room; it is deleted then, and made
//! again once there is room for it.
//!
//! 32 MiB: the database writes what it changes into its journal first, which is moved into the
//! database every 4 MiB; a sign-in, the deleting of a backup and the sweep after it stay well below
//! eight of those. A larger file would only take room from a small disk.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use super::files::{remove_if_there, sync_folder};

pub const BALLAST_BYTES: u64 = 32 * 1024 * 1024;

const FILE: &str = "reserve.bin";
const UNFINISHED: &str = "reserve.bin.new";
/// Written at a time.
const BLOCK: usize = 1024 * 1024;

/// Whether the room is being held.
pub fn is_there(folder: &Path) -> bool {
    folder.join(FILE).exists()
}

/// Frees the room when less than half of it is free beside it. `true` when it did.
pub fn release(folder: &Path, size: u64) -> io::Result<bool> {
    if !is_there(folder) || fs4::available_space(folder)? >= size / 2 {
        return Ok(false);
    }
    fs::remove_file(folder.join(FILE))?;
    sync_folder(folder)?;
    Ok(true)
}

/// Makes the file, unless it is there or the disk could not spare it: as much again has to stay
/// free, or it would be released at once.
pub fn keep(folder: &Path, size: u64) -> io::Result<()> {
    let unfinished = folder.join(UNFINISHED);
    remove_if_there(&unfinished)?;
    if size == 0 || is_there(folder) || fs4::available_space(folder)? < size.saturating_mul(2) {
        return Ok(());
    }
    let written = write(&unfinished, size).and_then(|()| {
        fs::rename(&unfinished, folder.join(FILE))?;
        sync_folder(folder)
    });
    if written.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    written
}

/// Random bytes: a file system that compresses, or leaves holes for zeros, would hold no room.
fn write(path: &Path, size: u64) -> io::Result<()> {
    let mut block = vec![0; BLOCK];
    getrandom::fill(&mut block).map_err(|_| io::Error::other("no random numbers"))?;
    let mut file = fs::File::create_new(path)?;
    let mut left = size;
    let mut number: u64 = 0;
    while left > 0 {
        // Each block is another one, for file systems that store equal ones once.
        block[..8].copy_from_slice(&number.to_le_bytes());
        number += 1;
        let part = left.min(BLOCK as u64) as usize;
        file.write_all(&block[..part])?;
        left -= part as u64;
    }
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u64 = 3 * BLOCK as u64 / 2;

    fn folder(test: &str) -> std::path::PathBuf {
        let folder = crate::place::place("ballast").join(test);
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn the_room_is_really_taken_and_left_alone_while_the_disk_has_more() {
        let folder = folder("kept");
        keep(&folder, SIZE).unwrap();
        let bytes = fs::read(folder.join(FILE)).unwrap();
        assert_eq!(bytes.len() as u64, SIZE);
        assert!(bytes[8..BLOCK].iter().any(|byte| *byte != 0));
        assert!(!folder.join(UNFINISHED).exists());
        // The disk of the tests has more than half of it free.
        assert!(!release(&folder, SIZE).unwrap());
        assert!(is_there(&folder));
        // A disk with less than half of it free, as far as the size says.
        assert!(release(&folder, u64::MAX).unwrap());
        assert!(!is_there(&folder));
        assert!(!release(&folder, u64::MAX).unwrap());
    }

    #[test]
    fn a_disk_that_cannot_spare_the_room_gets_no_file() {
        let folder = folder("small-disk");
        fs::write(folder.join(UNFINISHED), b"cut off").unwrap();
        keep(&folder, u64::MAX / 4).unwrap();
        assert!(!is_there(&folder));
        assert!(!folder.join(UNFINISHED).exists());
        keep(&folder, 0).unwrap();
        assert!(!is_there(&folder));
    }
}
