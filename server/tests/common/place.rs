//! Where a test keeps its files: below `tests/.tmp/server/<process>`, so that two runs of the tests
//! at once in one working copy do not delete each other's folders.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::OnceLock;

const LOCK: &str = "lock";

/// The folder of a test, the same one each time in this process. Nothing is made or emptied.
pub fn place(test: &str) -> PathBuf {
    static OWN: OnceLock<(PathBuf, File)> = OnceLock::new();
    let (own, _alive) = OWN.get_or_init(|| {
        let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp/server");
        begin(&all, &process::id().to_string())
    });
    own.join(test)
}

/// Makes the folder of a process, and deletes those of processes that are gone. The lock says that
/// one still runs; the system frees it however the process ends.
fn begin(all: &Path, own: &str) -> (PathBuf, File) {
    fs::create_dir_all(all).unwrap();
    // One process at a time: a folder that is new has no lock for a moment.
    let door = File::create(all.join(LOCK)).unwrap();
    door.lock().unwrap();
    for entry in fs::read_dir(all).unwrap() {
        let path = entry.unwrap().path();
        let Some(process) = path
            .extension()
            .is_some_and(|kind| kind == LOCK)
            .then(|| path.with_extension(""))
        else {
            continue;
        };
        let gone = File::open(&path).is_ok_and(|lock| lock.try_lock().is_ok());
        // Whatever holds a file of it lets go some day; the next run tries again.
        if gone && (!process.exists() || fs::remove_dir_all(&process).is_ok()) {
            let _ = fs::remove_file(&path);
        }
    }
    let alive = File::create(all.join(own).with_extension(LOCK)).unwrap();
    alive.lock().unwrap();
    let folder = all.join(own);
    fs::create_dir_all(&folder).unwrap();
    (folder, alive)
}

#[test]
fn a_run_of_the_tests_leaves_the_folders_of_another_one_alone() {
    let all = place("places");
    let _ = fs::remove_dir_all(&all);
    let (first, alive) = begin(&all, "1");
    fs::write(first.join("file"), b"x").unwrap();
    let (second, _still) = begin(&all, "2");
    assert!(first.join("file").exists(), "it still runs");
    assert_ne!(first, second);
    // Unlocked and not only dropped: a program that another test starts at this moment holds a copy of
    // the handle until it runs, and on Linux the lock with it.
    alive.unlock().unwrap();
    let _third = begin(&all, "3");
    assert!(!first.exists() && !all.join("1.lock").exists(), "over");
    assert!(second.exists());
}
