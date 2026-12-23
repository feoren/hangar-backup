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

/// What a program of somebody else does that keeps a file back with an oplock, as an editor or
/// a virus scanner may, or somebody who wants the backup to wait.
#[cfg(windows)]
pub mod oplock;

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
        // Whatever the umask says: the agent refuses a folder that a group can change.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A thread of the agent may still be writing its status: the folder goes a moment later.
        for _ in 0..200 {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => return,
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::time::Duration;

    use super::*;

    /// The thread that writes the status may still have a file open when a test ends.
    #[test]
    fn a_test_folder_goes_although_a_file_in_it_is_open_for_a_moment() {
        let dir = TempDir::new("testutil-held");
        let path = dir.path().to_owned();
        std::fs::write(path.join("status.json"), "{}").unwrap();
        let mut options = std::fs::OpenOptions::new();
        options.read(true).share_mode(0);
        let held = options.open(path.join("status.json")).unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
        });
        drop(dir);
        writer.join().unwrap();
        assert!(!path.exists());
    }
}
