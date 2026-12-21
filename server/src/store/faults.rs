//! Only with the feature `faults`, for tests: writes below a folder fail part way as on a full disk,
//! and the database can be made full. A real full disk would take the test machine's other work
//! down with it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Folders, each with the bytes a file below it gets before the disk is full. Keyed by folder, so
/// tests that run at the same time do not meet.
static FULL: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());

fn full() -> MutexGuard<'static, Vec<(PathBuf, usize)>> {
    FULL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every file written below `folder` from now on gets `room` bytes, then the disk is full.
pub fn fill_disk(folder: &Path, room: usize) {
    let mut full = full();
    full.retain(|(other, _)| other != folder);
    full.push((folder.to_owned(), room));
}

/// Writes below `folder` work again.
pub fn free_disk(folder: &Path) {
    full().retain(|(other, _)| other != folder);
}

/// How many bytes `path` gets, if its disk is to be full.
pub(super) fn room(path: &Path) -> Option<usize> {
    full()
        .iter()
        .find(|(folder, _)| path.starts_with(folder))
        .map(|(_, room)| *room)
}
