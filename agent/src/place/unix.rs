//! Open folders on Linux and macOS.

use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use hangar_backup_protocol::Entry;
use rustix::fs::{
    self, AtFlags, FileType, Gid, Mode, OFlags, RawMode, RenameFlags, Stat, Timespec, Timestamps,
    Uid, UTIME_OMIT,
};
use rustix::io::Errno;

use super::{Budget, Found, Handover, Kind, Lacking, Unsafe};

/// Device and inode.
pub type Key = (u64, u64);

const NEW_FILE: Mode = Mode::from_raw_mode(0o600);
const NEW_FOLDER: Mode = Mode::from_raw_mode(0o700);
/// A program with these runs as its owner or group.
const SPECIAL: RawMode = 0o6000;

pub struct Dir(OwnedFd, Budget);

// The types of these differ between the systems.
#[allow(clippy::unnecessary_cast)]
fn key(stat: &Stat) -> Key {
    (stat.st_dev as u64, stat.st_ino as u64)
}

/// Root or the agent's own user.
fn is_own(uid: u32) -> bool {
    uid == 0 || uid == rustix::process::geteuid().as_raw()
}

impl Dir {
    pub fn start(start: &str, budget: &Budget) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        Self(fs::open(start, flags, Mode::empty())?, budget.clone()).allowed()
    }

    fn id(&self) -> Option<Key> {
        // Nothing is asked when there is nothing to keep out.
        match self.1.own.is_empty() {
            true => None,
            false => fs::fstat(&self.0).ok().map(|stat| key(&stat)),
        }
    }

    /// Unless it is one of the agent's own.
    fn allowed(self) -> io::Result<Self> {
        match self.1.own.is_folder(self.id()) {
            true => Err(io::Error::other(Unsafe::Own)),
            false => Ok(self),
        }
    }

    /// Fails for a name the agent keeps for itself here.
    pub fn spare(&self, name: &str) -> io::Result<()> {
        match self.1.own.is_name(self.id(), name) {
            true => Err(io::Error::other(Unsafe::Own)),
            false => Ok(()),
        }
    }

    /// Fails for a link.
    pub fn open(&self, name: &str) -> io::Result<Self> {
        self.spare(name)?;
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let open = |how| fs::openat(&self.0, name, flags | how, Mode::empty());
        match open(OFlags::RDONLY) {
            // Passing through needs less than listing, as in `/home` of some systems.
            #[cfg(target_os = "linux")]
            Err(Errno::ACCESS) => Self(open(OFlags::PATH)?, self.1.clone()).allowed(),
            opened => Self(opened?, self.1.clone()).allowed(),
        }
    }

    pub fn make(&self, name: &str) -> io::Result<()> {
        self.spare(name)?;
        Ok(fs::mkdirat(&self.0, name, NEW_FOLDER)?)
    }

    /// New folders are for the agent's user only anyway.
    pub fn make_private(&self, name: &str) -> io::Result<()> {
        self.make(name)
    }

    #[allow(clippy::unnecessary_cast)] // As above.
    pub fn look(&self, name: &str) -> io::Result<Option<Found>> {
        let stat = match fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let kind = match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => Kind::File,
            FileType::Directory => Kind::Folder,
            FileType::Symlink => Kind::Link,
            _ => Kind::Other,
        };
        Ok(Some(Found {
            kind,
            key: key(&stat),
            linked: kind != Kind::Folder && stat.st_nlink > 1,
            short: false,
            modified_ns: (stat.st_mtime as i64)
                .saturating_mul(1_000_000_000)
                .saturating_add(stat.st_mtime_nsec as i64),
            size: u64::try_from(stat.st_size).unwrap_or_default(),
            stranger: (!is_own(stat.st_uid)).then_some(stat.st_uid),
            exposed: false,
        }))
    }

    /// The target of a link that belongs to root or the agent's own user. So must the folder it
    /// is in: whoever may write there could have moved a link of theirs to this name.
    pub fn trusted_link(&self, name: &str) -> io::Result<Option<String>> {
        let folder = fs::fstat(&self.0)?;
        let stat = fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let shared = Mode::from_raw_mode(folder.st_mode).intersects(Mode::WGRP | Mode::WOTH);
        if shared || !is_own(folder.st_uid) || !is_own(stat.st_uid) {
            return Ok(None);
        }
        let target = fs::readlinkat(&self.0, name, Vec::new())?;
        Ok(CStr::to_str(&target).ok().map(str::to_owned))
    }

    /// Where the link under `name` leads, as it is written in it.
    pub fn link_target(&self, name: &str) -> io::Result<Option<String>> {
        let target = fs::readlinkat(&self.0, name, Vec::new())?;
        Ok(CStr::to_str(&target).ok().map(str::to_owned))
    }

    /// A new file only the agent's user may read.
    pub fn create(&self, name: &str) -> io::Result<File> {
        self.spare(name)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(fs::openat(&self.0, name, flags, NEW_FILE)?.into())
    }

    /// As [`Dir::create`]: there are no rights to take away on Unix beyond the mode.
    pub fn create_private(&self, name: &str) -> io::Result<File> {
        self.create(name)
    }

    /// A file that is there, for reading. Fails for a link.
    pub fn open_file(&self, name: &str) -> io::Result<File> {
        // Not blocking and without a terminal: a pipe under the name must not hold the agent up.
        let flags =
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
        let fd = fs::openat(&self.0, name, flags, Mode::empty())?;
        match FileType::from_raw_mode(fs::fstat(&fd)?.st_mode) {
            FileType::RegularFile => Ok(fd.into()),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    /// A file or link, never a folder.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        self.spare(name)?;
        Ok(fs::unlinkat(&self.0, name, AtFlags::empty())?)
    }

    /// Takes the place of a file or link in one step.
    pub fn replace(&self, from: &str, to: &str) -> io::Result<()> {
        self.spare(to)?;
        Ok(fs::renameat(&self.0, from, &self.0, to)?)
    }

    /// Fails when there is anything.
    pub fn place(&self, from: &str, to: &str) -> io::Result<()> {
        self.spare(to)?;
        let flags = RenameFlags::NOREPLACE;
        match fs::renameat_with(&self.0, from, &self.0, to, flags) {
            // Not every file system can do it in one step. A new hard link fails with `EEXIST`
            // in one step as well, however many other writers there are, and then the old name
            // goes. Where even that is not possible the file is not placed: replacing would
            // destroy what somebody put there in the meantime.
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => self.place_by_link(from, to),
            placed => Ok(placed?),
        }
    }

    fn place_by_link(&self, from: &str, to: &str) -> io::Result<()> {
        fs::linkat(&self.0, from, &self.0, to, AtFlags::empty())?;
        Ok(fs::unlinkat(&self.0, from, AtFlags::empty())?)
    }

    pub fn link(&self, name: &str, target: &str, _folder: bool) -> io::Result<()> {
        self.spare(name)?;
        Ok(fs::symlinkat(target, &self.0, name)?)
    }

    /// Makes the new names in this folder durable.
    pub fn sync(&self) {
        // Best effort: some file systems refuse it for folders. The files themselves are synced.
        let _ = fs::fsync(&self.0);
    }

    /// Owner, permissions and time of this folder itself.
    pub fn finish(&self, entry: &Entry, handover: Handover) -> io::Result<Lacking> {
        finish(self.0.as_fd(), entry, handover)
    }

    /// Whether it is still as [`Dir::make`] leaves it. Then a marker in it is no trick to have
    /// the permissions of another folder changed.
    pub fn is_unfinished(&self) -> bool {
        fs::fstat(&self.0).is_ok_and(|stat| {
            let mode = Mode::from_raw_mode(stat.st_mode) & Mode::from_raw_mode(0o777);
            stat.st_uid == rustix::process::geteuid().as_raw() && mode == NEW_FOLDER
        })
    }

    /// Whether somebody else than root or the agent's user owns it.
    /// On Unix a folder of another user is worth the warning.
    pub fn is_exposed(&self) -> bool {
        self.is_strange()
    }

    pub fn is_strange(&self) -> bool {
        fs::fstat(&self.0).is_ok_and(|stat| !is_own(stat.st_uid))
    }

    /// Only the time of this folder.
    pub fn finish_time(&self, entry: &Entry) -> io::Result<()> {
        Ok(fs::futimens(&self.0, &times(entry))?)
    }

    pub fn finish_link(
        &self,
        name: &str,
        entry: &Entry,
        handover: Handover,
    ) -> io::Result<Lacking> {
        // Held, so whoever may write in this folder cannot put something else under the name and
        // have it given to them.
        #[cfg(target_os = "macos")]
        let how = OFlags::RDONLY | OFlags::SYMLINK | OFlags::NONBLOCK;
        #[cfg(not(target_os = "macos"))]
        let how = OFlags::PATH | OFlags::NOFOLLOW;
        let link = fs::openat(&self.0, name, how | OFlags::CLOEXEC, Mode::empty())?;
        if FileType::from_raw_mode(fs::fstat(&link)?.st_mode) != FileType::Symlink {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let lacking = Lacking {
            owner: give(entry, handover, |uid, gid| {
                #[cfg(target_os = "macos")]
                return fs::fchown(&link, uid, gid);
                #[cfg(not(target_os = "macos"))]
                fs::chownat(&link, "", uid, gid, AtFlags::EMPTY_PATH)
            })?,
            special: false,
        };
        // By name, as older kernels know no other way; a time gives nobody any rights.
        fs::utimensat(&self.0, name, &times(entry), AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(lacking)
    }

    /// Everything that can be set before the file has its name.
    pub fn finish_file(
        &self,
        file: &File,
        entry: &Entry,
        handover: Handover,
    ) -> io::Result<Lacking> {
        finish(file.as_fd(), entry, handover)
    }

    /// Everything is set already.
    pub fn finish_placed(&self, _file: &File, _entry: &Entry) -> io::Result<()> {
        Ok(())
    }
}

fn finish(file: BorrowedFd<'_>, entry: &Entry, handover: Handover) -> io::Result<Lacking> {
    // First the owner: changing it takes the special bits away.
    let mut lacking = Lacking {
        owner: give(entry, handover, |uid, gid| fs::fchown(file, uid, gid))?,
        special: false,
    };
    // Windows has no permissions to bring along, so what is private stays private.
    if let Some(mode) = entry.mode {
        let mut mode = mode as RawMode & 0o7777;
        // With another owner than it had, or one nobody knows, such a program would run as somebody
        // it never belonged to.
        let known = entry.uid.is_some() && entry.gid.is_some() && !lacking.owner;
        if mode & SPECIAL != 0 && !(handover.special && known) {
            mode &= !SPECIAL;
            lacking.special = true;
        }
        fs::fchmod(file, Mode::from_raw_mode(mode))?;
    }
    fs::futimens(file, &times(entry))?;
    Ok(lacking)
}

/// Gives something to the owner it had. `true` when it has another one now.
fn give(
    entry: &Entry,
    handover: Handover,
    chown: impl FnOnce(Option<Uid>, Option<Gid>) -> Result<(), Errno>,
) -> io::Result<bool> {
    if !handover.owner {
        return Ok(entry.uid.is_some() || entry.gid.is_some());
    }
    // The highest number is none: it means "leave it" to the system.
    let usable = |id: &u32| *id != u32::MAX;
    let (uid, gid) = (entry.uid.filter(usable), entry.gid.filter(usable));
    let unknown = uid != entry.uid || gid != entry.gid;
    let owned = chown(uid.map(Uid::from_raw), gid.map(Gid::from_raw));
    Ok(lacks_rights(owned)? || unknown)
}

/// Only root may give files away. Everything else is restored all the same.
fn lacks_rights(owned: Result<(), Errno>) -> io::Result<bool> {
    match owned {
        Ok(()) => Ok(false),
        Err(Errno::PERM | Errno::INVAL | Errno::NOTSUP) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

fn times(entry: &Entry) -> Timestamps {
    const SECOND: i64 = 1_000_000_000;
    Timestamps {
        last_access: Timespec {
            tv_sec: 0,
            tv_nsec: UTIME_OMIT as _,
        },
        last_modification: Timespec {
            tv_sec: entry.modified_ns.div_euclid(SECOND),
            tv_nsec: entry.modified_ns.rem_euclid(SECOND) as _,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever may write in a folder could move a link there that belongs to the agent.
    #[test]
    fn a_link_counts_only_where_nobody_else_can_put_one() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp");
        let root = root.join(format!("agent-trusted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = Dir::start(root.to_str().unwrap(), &super::super::Budget::default()).unwrap();
        dir.link("link", "/elsewhere", true).unwrap();
        for (mode, trusted) in [(0o755, true), (0o775, false), (0o1777, false)] {
            fs::fchmod(&dir.0, Mode::from_raw_mode(mode)).unwrap();
            let target = trusted.then(|| "/elsewhere".to_owned());
            assert_eq!(dir.trusted_link("link").unwrap(), target, "{mode:o}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Where a file system cannot refuse to replace in one step, a name that is taken still
    /// stays what it is.
    #[test]
    fn placing_by_link_never_replaces() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp");
        let root = root.join(format!("agent-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let dir = Dir::start(root.to_str().unwrap(), &super::super::Budget::default()).unwrap();
        std::fs::write(root.join("new"), b"new").unwrap();
        std::fs::write(root.join("taken"), b"precious").unwrap();
        let error = dir.place_by_link("new", "taken").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(root.join("taken")).unwrap(), b"precious");
        assert_eq!(std::fs::read(root.join("new")).unwrap(), b"new");
        dir.place_by_link("new", "free").unwrap();
        assert_eq!(std::fs::read(root.join("free")).unwrap(), b"new");
        assert!(!root.join("new").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
