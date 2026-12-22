//! Hooks for tests that meet what no file system of the test machine does: file numbers that change
//! with every look, and a file that is replaced between being looked at and being opened. Only built
//! with the feature `test-hooks`, which the tests of this package switch on.
//!
//! The state is shared by the whole process, so a test takes [`Hooks::take`] first; the next test
//! gets everything off again.

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// How the file numbers behave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbers {
    /// As the file system gives them.
    Real,
    /// Another number on every look, and the file system says so (as FAT or sshfs do).
    ChangingAndKnown,
    /// Another number on every look, and nothing says so: what the agent must not meet unprepared,
    /// to show that the test notices.
    ChangingUnknown,
}

type OpenHook = Box<dyn FnMut(&Path) + Send>;

static NUMBERS: AtomicU8 = AtomicU8::new(0);
#[cfg(unix)]
static LOOKS: AtomicU64 = AtomicU64::new(0);
static BEFORE_OPEN: Mutex<Option<OpenHook>> = Mutex::new(None);
static STATFS: AtomicU64 = AtomicU64::new(0);
static TAKEN: Mutex<()> = Mutex::new(());

/// Holds the hooks for one test; resets them on drop.
pub struct Hooks(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Hooks {
    pub fn take() -> Self {
        let guard = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
        reset();
        Self(guard)
    }

    pub fn numbers(&self, numbers: Numbers) {
        NUMBERS.store(numbers as u8, Ordering::SeqCst);
    }

    /// How often the agent asked a file system for its kind since the hooks were taken.
    pub fn statfs_calls(&self) -> u64 {
        STATFS.load(Ordering::SeqCst)
    }

    /// Runs `hook` with the path of every file just before it is opened for reading.
    pub fn before_open(&self, hook: impl FnMut(&Path) + Send + 'static) {
        *BEFORE_OPEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        reset();
    }
}

fn reset() {
    NUMBERS.store(Numbers::Real as u8, Ordering::SeqCst);
    STATFS.store(0, Ordering::SeqCst);
    *BEFORE_OPEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

#[cfg(unix)]
fn mode() -> u8 {
    NUMBERS.load(Ordering::SeqCst)
}

/// What the file systems are reported to be.
#[cfg(unix)]
pub(crate) fn numbers_unreliable() -> bool {
    mode() == Numbers::ChangingAndKnown as u8
}

/// Added to every file number that is read.
#[cfg(unix)]
pub(crate) fn shift() -> u64 {
    match mode() {
        0 => 0,
        _ => LOOKS.fetch_add(1, Ordering::SeqCst) + 1,
    }
}

#[cfg(unix)]
pub(crate) fn count_statfs() {
    STATFS.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn before_open(path: &Path) {
    let mut hook = BEFORE_OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(hook) = hook.as_mut() {
        hook(path);
    }
}
