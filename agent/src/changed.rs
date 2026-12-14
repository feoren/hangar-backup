//! When a file last changed in any way. Programs can give a file its old modification time back,
//! and some do (containers of encrypted disks, for one); the time the system keeps for itself still
//! tells.

use std::fs::{File, Metadata};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::read::modified_ns;

/// Nanoseconds since 1970, and the modification time where the file system knows no better. `None`
/// when it cannot be told: the file has to be read.
pub fn of_file(file: &File, meta: &Metadata) -> Option<i64> {
    #[cfg(unix)]
    {
        let _ = file;
        of_meta(meta)
    }
    #[cfg(windows)]
    {
        windows::change_time(file, meta)
    }
}

/// As [`of_file`], for what lies at `path` itself.
pub fn of_path(path: &Path, meta: &Metadata) -> Option<i64> {
    #[cfg(unix)]
    {
        let _ = path;
        of_meta(meta)
    }
    #[cfg(windows)]
    {
        windows::change_time(&windows::open(path).ok()?, meta)
    }
}

/// Whether a change after `opened` is sure to show in another time than `changed`, see
/// [`crate::Timing::settle`].
pub fn settled(changed: i64, opened: SystemTime, settle: Duration) -> bool {
    opened
        .checked_sub(settle)
        .and_then(|before| before.duration_since(UNIX_EPOCH).ok())
        .and_then(|since| i64::try_from(since.as_nanos()).ok())
        .is_some_and(|before| changed < before)
}

#[cfg(unix)]
fn of_meta(meta: &Metadata) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    match (meta.ctime(), meta.ctime_nsec()) {
        (0, 0) => Some(modified_ns(meta)),
        (seconds, nanos) => seconds.checked_mul(1_000_000_000)?.checked_add(nanos),
    }
}

#[cfg(windows)]
mod windows {
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };

    use super::modified_ns;

    /// 1970 in steps of 100 nanoseconds since 1601.
    const UNIX_EPOCH: i64 = 116_444_736_000_000_000;

    /// Works as well when another program keeps the file to itself.
    pub fn open(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    pub fn change_time(file: &File, meta: &Metadata) -> Option<i64> {
        let mut info = FILE_BASIC_INFO::default();
        // SAFETY: the handle is open for as long as `file` lives, and `info` is the structure this
        // class fills, with its size.
        let read = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&raw mut info).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        match (read, info.ChangeTime) {
            (0, _) => None,
            // FAT has none.
            (_, 0) => Some(modified_ns(meta)),
            (_, time) => time.checked_sub(UNIX_EPOCH)?.checked_mul(100),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn a_time_counts_only_once_it_is_over() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000);
        let second = 1_000_000_000;
        let settled = |changed| settled(changed, now, Duration::from_secs(60));
        assert!(settled(900 * second));
        assert!(settled(-5));
        assert!(!settled(950 * second));
        assert!(!settled(1_000 * second));
        assert!(!settled(2_000 * second), "a clock that is ahead");
    }

    #[test]
    fn a_modification_time_that_was_put_back_shows() {
        let dir = TempDir::new("changed");
        let path = dir.path().join("a");
        std::fs::write(&path, b"one").unwrap();
        let before = std::fs::symlink_metadata(&path).unwrap();
        let first = of_path(&path, &before).unwrap();
        assert_eq!(of_path(&path, &before), Some(first));
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(&path, b"two").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(before.modified().unwrap()).unwrap();
        let after = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        assert!(of_path(&path, &after).unwrap() > first);
        assert_eq!(of_file(&file, &after), of_path(&path, &after));
        // Roughly now, so the epoch is right.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let age = now.as_nanos() as i64 - first;
        assert!((0..60_000_000_000).contains(&age), "{age}");
    }
}
