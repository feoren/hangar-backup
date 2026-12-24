//! Whether the file numbers (inodes) of a file system can be trusted. Some file systems make them
//! up when a file is looked at and may hand out another one the next time: a USB stick with FAT or
//! exFAT, a drive mounted through FUSE (sshfs and kin) and a share through SMB.
//! A comparison that needs the same number then calls an unchanged folder or file a different one.
//! There the number is left out and the device alone vouches for where something lies.

#[cfg(unix)]
use std::os::fd::AsFd;
#[cfg(all(unix, any(not(target_os = "linux"), test)))]
use std::path::Path;

/// What the agent has learned about the file systems below one path of a job, by device: one
/// question per device and not one per file.
pub struct Known<T = Numbers>(std::cell::RefCell<std::collections::HashMap<u64, T>>);

impl<T> Default for Known<T> {
    fn default() -> Self {
        Self(Default::default())
    }
}

impl<T: Copy> Known<T> {
    /// The answer for `device`; `ask` only when it has not been given yet.
    pub fn of(&self, device: u64, ask: impl FnOnce() -> T) -> T {
        if let Some(answer) = self.0.borrow().get(&device) {
            return *answer;
        }
        let answer = ask();
        self.0.borrow_mut().insert(device, answer);
        answer
    }
}

/// Whether a file system keeps a time of its own for the last change of a file, one that no
/// program can put back. Only then may a file with the size and times of last time go unread.
/// FAT and exFAT have none, what comes through FUSE or SMB says what the other end likes, and 9p
/// (WSL) is not documented. So it is only trusted where it is known to be there; NFS is one of
/// those, because its protocol lets no client set that time (RFC 1813, `sattr3`).
///
/// Windows answers this for each open file, see [`crate::changed`].
#[cfg(any(unix, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeTime {
    Own,
    /// None, or one that cannot be relied on: the file has to be read.
    Borrowed,
}

#[cfg(unix)]
impl ChangeTime {
    pub fn of_fd(fd: impl AsFd) -> Self {
        rustix::fs::fstatfs(fd).map_or(Self::Borrowed, |fs| change_time_of(&fs))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn of_path(path: &Path) -> Self {
        rustix::fs::statfs(path).map_or(Self::Borrowed, |fs| change_time_of(&fs))
    }
}

#[cfg(target_os = "linux")]
#[allow(clippy::unnecessary_cast)] // The type of the field differs between the architectures.
fn change_time_of(fs: &rustix::fs::StatFs) -> ChangeTime {
    change_time_by_type((fs.f_type as u64) & 0xffff_ffff)
}

/// By the type number of Linux (`linux/magic.h`).
#[cfg(any(target_os = "linux", test))]
fn change_time_by_type(kind: u64) -> ChangeTime {
    const EXT: u64 = 0xef53; // ext2, ext3, ext4
    const XFS: u64 = 0x5846_5342;
    const BTRFS: u64 = 0x9123_683e;
    const ZFS: u64 = 0x2fc1_2fc1;
    const F2FS: u64 = 0xf2f5_2010;
    const BCACHEFS: u64 = 0xca45_1a4e;
    const HFS_PLUS: u64 = 0x482b;
    const NTFS3: u64 = 0x7366_746e;
    const TMPFS: u64 = 0x0102_1994;
    const OVERLAY: u64 = 0x794c_7630;
    const NFS: u64 = 0x6969;
    match kind {
        EXT | XFS | BTRFS | ZFS | F2FS | BCACHEFS | HFS_PLUS | NTFS3 | TMPFS | OVERLAY | NFS => {
            ChangeTime::Own
        }
        _ => ChangeTime::Borrowed,
    }
}

#[cfg(target_os = "macos")]
fn change_time_of(fs: &rustix::fs::StatFs) -> ChangeTime {
    let name: Vec<u8> = fs
        .f_fstypename
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect();
    match name.as_slice() {
        b"apfs" | b"hfs" | b"zfs" | b"tmpfs" | b"nfs" => ChangeTime::Own,
        _ => ChangeTime::Borrowed,
    }
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn change_time_of(_fs: &rustix::fs::StatFs) -> ChangeTime {
    ChangeTime::Borrowed
}

/// What the file systems of the entry say, keyed by the device of its metadata.
pub fn device(meta: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.dev()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

/// What the file system of a file or folder promises about its numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub enum Numbers {
    /// A number stays with its file as long as the file exists.
    Lasting,
    /// A number may differ from one look to the next, or the file system does not say.
    Unreliable,
}

impl Numbers {
    /// The file system `path` lies on. A file system that cannot be asked counts as lasting: the
    /// stricter comparison is the safe one.
    #[cfg(all(unix, any(not(target_os = "linux"), test)))]
    pub fn of_path(path: &Path) -> Self {
        #[cfg(feature = "test-hooks")]
        if crate::testing::numbers_unreliable() {
            return Self::Unreliable;
        }
        #[cfg(feature = "test-hooks")]
        crate::testing::count_statfs();
        rustix::fs::statfs(path).map_or(Self::Lasting, |fs| from_statfs(&fs))
    }

    /// The file system of an open file or folder.
    #[cfg(unix)]
    pub fn of_fd(fd: impl AsFd) -> Self {
        #[cfg(feature = "test-hooks")]
        if crate::testing::numbers_unreliable() {
            return Self::Unreliable;
        }
        #[cfg(feature = "test-hooks")]
        crate::testing::count_statfs();
        rustix::fs::fstatfs(fd).map_or(Self::Lasting, |fs| from_statfs(&fs))
    }

    /// The file system of an open file.
    pub fn of_file(file: &std::fs::File) -> Self {
        #[cfg(unix)]
        {
            Self::of_fd(file)
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Self::Lasting
        }
    }
}

#[cfg(target_os = "linux")]
#[allow(clippy::unnecessary_cast)] // The type of the field differs between the architectures.
fn from_statfs(fs: &rustix::fs::StatFs) -> Numbers {
    by_type((fs.f_type as u64) & 0xffff_ffff)
}

/// By the type number of Linux (`linux/magic.h`).
#[cfg(any(target_os = "linux", test))]
fn by_type(kind: u64) -> Numbers {
    const MSDOS: u64 = 0x4d44; // FAT, VFAT
    const EXFAT: u64 = 0x2011_bab0;
    const FUSE: u64 = 0x6573_5546; // sshfs, rclone, exfat-fuse, ntfs-3g; also fuseblk
    const SMB: u64 = 0x517b;
    const CIFS: u64 = 0xff53_4d42;
    const SMB2: u64 = 0xfe53_4d42;
    // Not overlayfs: with its layers on one file system a number stays across a copy-up (kernel
    // documentation, since Linux 4.12, [UNVERIFIED] here), and otherwise it changes only once a
    // file is written, which a run sees as a change and looks at again. Treating it as unreliable
    // would weaken the checks for the whole root of a container.
    // WSL reaches the drives of Windows through it.
    const NINE_P: u64 = 0x0102_1997;
    match kind {
        MSDOS | EXFAT | FUSE | SMB | CIFS | SMB2 | NINE_P => Numbers::Unreliable,
        _ => Numbers::Lasting,
    }
}

#[cfg(target_os = "macos")]
fn from_statfs(fs: &rustix::fs::StatFs) -> Numbers {
    let name: Vec<u8> = fs
        .f_fstypename
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect();
    by_name(&name)
}

/// By the name of the file system on macOS.
#[cfg(any(target_os = "macos", test))]
fn by_name(name: &[u8]) -> Numbers {
    match name {
        b"msdos" | b"exfat" | b"smbfs" | b"macfuse" | b"osxfuse" | b"fuse" | b"webdav" => {
            Numbers::Unreliable
        }
        _ => Numbers::Lasting,
    }
}

/// Other systems of the Unix family: nothing known, so the numbers count.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn from_statfs(_fs: &rustix::fs::StatFs) -> Numbers {
    Numbers::Lasting
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_systems_that_make_numbers_up_are_told_by_their_type() {
        // [UNVERIFIED] on real devices: the constants are those of linux/magic.h.
        // FAT, exFAT, FUSE, SMB, CIFS, SMB2, 9p.
        for kind in [
            0x4d44,
            0x2011_bab0,
            0x6573_5546,
            0x517b,
            0xff53_4d42,
            0xfe53_4d42,
            0x0102_1997,
        ] {
            assert_eq!(by_type(kind), Numbers::Unreliable, "{kind:#x}");
        }
        // ext4, xfs, btrfs, tmpfs, nfs, ntfs.
        for kind in [
            0xef53,
            0x5846_5342,
            0x9123_683e,
            0x0102_1994,
            0x6969,
            0x5346_544e,
        ] {
            assert_eq!(by_type(kind), Numbers::Lasting, "{kind:#x}");
        }
        assert_eq!(by_name(b"msdos"), Numbers::Unreliable);
        assert_eq!(by_name(b"exfat"), Numbers::Unreliable);
        assert_eq!(by_name(b"apfs"), Numbers::Lasting);
    }

    #[test]
    fn only_a_change_time_of_the_file_systems_own_is_trusted() {
        // ext4, xfs, btrfs, tmpfs, nfs, overlayfs.
        for kind in [
            0xef53,
            0x5846_5342,
            0x9123_683e,
            0x0102_1994,
            0x6969,
            0x794c_7630,
        ] {
            assert_eq!(change_time_by_type(kind), ChangeTime::Own, "{kind:#x}");
        }
        // FAT, exFAT, FUSE, SMB, CIFS, SMB2, 9p, and one nobody has heard of.
        for kind in [
            0x4d44,
            0x2011_bab0,
            0x6573_5546,
            0x517b,
            0xff53_4d42,
            0xfe53_4d42,
            0x0102_1997,
            0x1234_5678,
        ] {
            assert_eq!(change_time_by_type(kind), ChangeTime::Borrowed, "{kind:#x}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_test_folders_lie_on_a_file_system_that_is_asked() {
        // Whatever the project lies on, both ways of asking agree.
        let dir = crate::testutil::TempDir::new("numbers");
        let file = std::fs::File::open(dir.path()).unwrap();
        assert_eq!(Numbers::of_path(dir.path()), Numbers::of_fd(&file));
    }
}
