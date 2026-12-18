//! Test folders live in `tests/.tmp/` of the project, never anywhere else.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
#[cfg(windows)]
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The shadow copy service makes one set at a time, for the whole system, so the tests that make
/// one take turns.
#[cfg(windows)]
pub fn vss_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a missing shadow copy is a failure of the test and not a reason to skip it: the CI runner
/// is an administrator and sets this. The variable is empty where it makes no sense.
#[cfg(windows)]
pub fn vss_required() -> bool {
    std::env::var("HANGAR_REQUIRE_VSS").is_ok_and(|value| value == "1")
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = format!(
            "agent-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp")
            .join(unique);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
