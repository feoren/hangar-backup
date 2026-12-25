//! Hooks for tests that meet what no file system of the test machine does: file numbers that change
//! with every look, and a file that is replaced between being looked at and being opened. Only built
//! with the feature `test-hooks`, which the tests of this package switch on.
//!
//! The state is shared by the whole process, so a test takes [`Hooks::take`] first; the next test
//! gets everything off again.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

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
type PlaceHook = Box<dyn FnMut(&str) -> io::Result<()> + Send>;

static NUMBERS: AtomicU8 = AtomicU8::new(0);
#[cfg(unix)]
static LOOKS: AtomicU64 = AtomicU64::new(0);
static BEFORE_OPEN: Mutex<Option<OpenHook>> = Mutex::new(None);
static BEFORE_PLACE: Mutex<Option<PlaceHook>> = Mutex::new(None);
/// Threads that may still be started to write restored files.
static THREADS: AtomicU64 = AtomicU64::new(u64::MAX);
static STATFS: AtomicU64 = AtomicU64::new(0);
static TAKEN: Mutex<()> = Mutex::new(());
/// Milliseconds the drives and the folders take to answer, as behind a dead drive.
static SLOW: AtomicU64 = AtomicU64::new(0);
static DRIVES_ASKED: AtomicU64 = AtomicU64::new(0);
static HIDDEN: AtomicBool = AtomicBool::new(false);
static ON_BATTERY: AtomicBool = AtomicBool::new(false);
/// Not reset with the hooks: each agent has a folder of its own.
static BROKEN: Mutex<Vec<(std::path::PathBuf, String)>> = Mutex::new(Vec::new());

/// The part `name` of the agent with the folder `dir` panics, as after a bug in it.
pub fn break_part(dir: &Path, name: &str) {
    let mut broken = BROKEN.lock().unwrap_or_else(PoisonError::into_inner);
    broken.push((dir.to_owned(), name.to_owned()));
}

pub(crate) fn part_runs(dir: &Path, name: &str) {
    let broken = BROKEN.lock().unwrap_or_else(PoisonError::into_inner);
    let fails = broken.iter().any(|(at, part)| at == dir && part == name);
    drop(broken);
    assert!(!fails, "broken for a test");
}

/// The mount point and volume of the drive `path` lies on, for a test of a job that waits for it.
pub fn drive_of(path: &str) -> Option<(String, String)> {
    let drives = crate::drives::list();
    let holding = drives.into_iter().filter(|drive| {
        let root = drive.path.trim_end_matches('/');
        path.get(..root.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(root))
    });
    let drive = holding.max_by_key(|drive| drive.path.len())?;
    Some((drive.path, drive.volume?))
}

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

    /// Asking the computer for its drives and folders takes this long.
    pub fn slow_listing(&self, wait: Duration) {
        SLOW.store(wait.as_millis() as u64, Ordering::SeqCst);
    }

    /// Whether the computer says that it runs on its battery.
    pub fn on_battery(&self, on: bool) {
        ON_BATTERY.store(on, Ordering::SeqCst);
    }

    /// The drives are there again after [`hide_drives`].
    pub fn show_drives(&self) {
        HIDDEN.store(false, Ordering::SeqCst);
    }

    /// How often the drives were asked for since the hooks were taken.
    pub fn drives_asked(&self) -> u64 {
        DRIVES_ASKED.load(Ordering::SeqCst)
    }

    /// Runs `hook` with the path of every file just before it is opened for reading.
    pub fn before_open(&self, hook: impl FnMut(&Path) + Send + 'static) {
        *BEFORE_OPEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }

    /// Runs `hook` with the name a restored file is about to get, on a file system where nothing
    /// may have that name yet. What it returns as an error is what the file system says.
    pub fn before_place(&self, hook: impl FnMut(&str) -> io::Result<()> + Send + 'static) {
        *BEFORE_PLACE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }

    /// The system starts only this many more threads that write restored files.
    pub fn restore_threads(&self, allowed: u64) {
        THREADS.store(allowed, Ordering::SeqCst);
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
    SLOW.store(0, Ordering::SeqCst);
    DRIVES_ASKED.store(0, Ordering::SeqCst);
    HIDDEN.store(false, Ordering::SeqCst);
    ON_BATTERY.store(false, Ordering::SeqCst);
    *BEFORE_OPEN.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *BEFORE_PLACE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    THREADS.store(u64::MAX, Ordering::SeqCst);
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

/// As when every drive is pulled out from here on.
pub fn hide_drives() {
    HIDDEN.store(true, Ordering::SeqCst);
}

pub(crate) fn runs_on_battery() -> bool {
    ON_BATTERY.load(Ordering::SeqCst)
}

pub(crate) fn drives_hidden() -> bool {
    HIDDEN.load(Ordering::SeqCst)
}

pub(crate) fn before_listing() {
    std::thread::sleep(Duration::from_millis(SLOW.load(Ordering::SeqCst)));
}

pub(crate) fn count_drives() {
    DRIVES_ASKED.fetch_add(1, Ordering::SeqCst);
    before_listing();
}

pub(crate) fn before_open(path: &Path) {
    let mut hook = BEFORE_OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(hook) = hook.as_mut() {
        hook(path);
    }
}

pub(crate) fn before_place(name: &str) -> io::Result<()> {
    let mut hook = BEFORE_PLACE.lock().unwrap_or_else(PoisonError::into_inner);
    match hook.as_mut() {
        Some(hook) => hook(name),
        None => Ok(()),
    }
}

/// Whether one more thread may be started.
pub(crate) fn takes_thread() -> bool {
    // Only the restore itself starts them, one after the other.
    let left = THREADS.load(Ordering::SeqCst);
    THREADS.store(left.saturating_sub(1), Ordering::SeqCst);
    left > 0
}
