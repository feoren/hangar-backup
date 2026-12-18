//! What a run counts and reports while it works: read by the progress task, written by the
//! walker and the uploader.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::{RunStats, Warning, MAX_WARNINGS};

#[derive(Default)]
pub struct Shared {
    pub files: AtomicU64,
    pub folders: AtomicU64,
    pub bytes: AtomicU64,
    pub files_read: AtomicU64,
    pub bytes_read: AtomicU64,
    pub bytes_uploaded: AtomicU64,
    skipped: AtomicU64,
    warned: AtomicBool,
    current: Mutex<Option<String>>,
    warnings: Mutex<Vec<Warning>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// `skipped` when the warning means something is missing from the backup, not only that it
    /// is not as it should be. Past [`MAX_WARNINGS`] only the count remains.
    pub fn warn(&self, path: &str, message: &str, skipped: bool) {
        self.warned.store(true, Relaxed);
        if skipped {
            self.skipped.fetch_add(1, Relaxed);
        }
        let mut warnings = lock(&self.warnings);
        if warnings.len() < MAX_WARNINGS {
            warnings.push(Warning {
                path: path.to_owned(),
                message: message.to_owned(),
            });
        }
    }

    pub fn warned(&self) -> bool {
        self.warned.load(Relaxed)
    }

    pub fn warnings(&self) -> Vec<Warning> {
        lock(&self.warnings).clone()
    }

    pub fn set_current(&self, path: &str) {
        *lock(&self.current) = Some(path.to_owned());
    }

    pub fn current(&self) -> Option<String> {
        lock(&self.current).clone()
    }

    pub fn stats(&self) -> RunStats {
        RunStats {
            files: self.files.load(Relaxed),
            folders: self.folders.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
            files_read: self.files_read.load(Relaxed),
            bytes_read: self.bytes_read.load(Relaxed),
            bytes_uploaded: self.bytes_uploaded.load(Relaxed),
            files_skipped: self.skipped.load(Relaxed),
        }
    }

    pub fn add(counter: &AtomicU64, amount: u64) {
        counter.fetch_add(amount, Relaxed);
    }

    /// Takes back what was counted for a read that is made again.
    pub fn take_back(counter: &AtomicU64, amount: u64) {
        let mut now = counter.load(Relaxed);
        while let Err(seen) =
            counter.compare_exchange_weak(now, now.saturating_sub(amount), Relaxed, Relaxed)
        {
            now = seen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_are_capped_but_counted() {
        let shared = Shared::default();
        assert!(!shared.warned());
        for _ in 0..MAX_WARNINGS + 5 {
            shared.warn("/a", "x", true);
        }
        shared.warn("/b", "changed", false);
        assert!(shared.warned());
        assert_eq!(shared.warnings().len(), MAX_WARNINGS);
        assert_eq!(shared.stats().files_skipped, MAX_WARNINGS as u64 + 5);
    }
}
