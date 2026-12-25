//! Open folders on Linux and macOS.

use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;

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

/// Gives a file that was written beside its place its name, see [`Dir::placer`].
pub struct Placer {
    fd: OwnedFd,
    from: String,
    to: String,
}

impl Placer {
    /// Fails when there is anything.
    pub fn place(&self) -> io::Result<()> {
        place_in(&self.fd, &self.from, &self.to)
    }

    /// Removes what was written and gets no name.
    pub fn discard(&self) {
        let _ = fs::unlinkat(&self.fd, self.from.as_str(), AtFlags::empty());
    }
}

fn place_in(folder: &OwnedFd, from: &str, to: &str) -> io::Result<()> {
    #[cfg(feature = "test-hooks")]
    crate::testing::before_place(to)?;
    let flags = RenameFlags::NOREPLACE;
    match fs::renameat_with(folder, from, folder, to, flags) {
        // Not every file system can do it in one step. A new hard link fails with `EEXIST`
        // in one step as well, however many other writers there are, and then the old name
        // goes. Where even that is not possible the file is not placed: replacing would
        // destroy what somebody put there in the meantime.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => place_by_link(folder, from, to),
        placed => Ok(placed?),
    }
}

/// Gives a file another name in the same folder, for good. Fails when there is anything.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let (Some(from), Some(name)) = (from.file_name(), to.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    // A name alone lies in the folder the program was started in.
    let folder = to.parent().filter(|folder| !folder.as_os_str().is_empty());
    let folder: OwnedFd = File::open(folder.unwrap_or(".".as_ref()))?.into();
    match fs::renameat_with(&folder, from, &folder, name, RenameFlags::NOREPLACE) {
        // As in `place_in`.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {
            fs::linkat(&folder, from, &folder, name, AtFlags::empty())?;
            fs::unlinkat(&folder, from, AtFlags::empty())?;
        }
        placed => placed?,
    }
    // Not every file system can; the name is there either way.
    let _ = fs::fsync(&folder);
    Ok(())
}

fn place_by_link(folder: &OwnedFd, from: &str, to: &str) -> io::Result<()> {
    fs::linkat(folder, from, folder, to, AtFlags::empty())?;
    Ok(fs::unlinkat(folder, from, AtFlags::empty())?)
}

pub struct Dir {
    fd: OwnedFd,
    budget: Budget,
    /// Somebody else than its owner may have put it here, under this name or that of a folder above.
    /// Only looked at for an order that follows no link.
    lent: bool,
}

// The types of these differ between the systems.
#[allow(clippy::unnecessary_cast)]
fn key(stat: &Stat) -> Key {
    (stat.st_dev as u64, stat.st_ino as u64)
}

/// Whether somebody else than its owner and root can have given a folder of `owner` its name in
/// `parent`.
#[allow(clippy::unnecessary_cast)] // As above.
fn is_lent(parent: &Stat, owner: u32) -> bool {
    const STICKY: RawMode = 0o1000;
    let mode = parent.st_mode as RawMode;
    let shared = Mode::from_raw_mode(mode).intersects(Mode::WGRP | Mode::WOTH);
    // In a sticky one everybody only moves what is their own.
    let open = shared && mode & STICKY == 0;
    open || !(is_own(parent.st_uid) || parent.st_uid == owner)
}

/// Root or the agent's own user.
fn is_own(uid: u32) -> bool {
    uid == 0 || uid == rustix::process::geteuid().as_raw()
}

impl Dir {
    pub fn start(start: &str, budget: &Budget) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let dir = Self {
            fd: fs::open(start, flags, Mode::empty())?,
            budget: budget.clone(),
            lent: false,
        };
        dir.allowed()
    }

    fn id(&self) -> Option<Key> {
        // Nothing is asked when there is nothing to keep out.
        match self.budget.own.is_empty() {
            true => None,
            false => fs::fstat(&self.fd).ok().map(|stat| key(&stat)),
        }
    }

    /// Unless it is one of the agent's own.
    fn allowed(self) -> io::Result<Self> {
        match self.budget.own.is_folder(self.id()) {
            true => Err(io::Error::other(Unsafe::Own)),
            false => Ok(self),
        }
    }

    /// Fails for a name the agent keeps for itself here.
    pub fn spare(&self, name: &str) -> io::Result<()> {
        match self.budget.own.is_name(self.id(), name) {
            true => Err(io::Error::other(Unsafe::Own)),
            false => Ok(()),
        }
    }

    /// Fails for a link.
    pub fn open(&self, name: &str) -> io::Result<Self> {
        self.spare(name)?;
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let open = |how| fs::openat(&self.fd, name, flags | how, Mode::empty());
        let fd = match open(OFlags::RDONLY) {
            // Passing through needs less than listing, as in `/home` of some systems.
            #[cfg(target_os = "linux")]
            Err(Errno::ACCESS) => open(OFlags::PATH)?,
            opened => opened?,
        };
        let lent = self.budget.no_links
            && (self.lent || is_lent(&fs::fstat(&self.fd)?, fs::fstat(&fd)?.st_uid));
        let dir = Self {
            fd,
            budget: self.budget.clone(),
            lent,
        };
        dir.allowed()
    }

    pub fn make(&self, name: &str) -> io::Result<()> {
        self.spare(name)?;
        Ok(fs::mkdirat(&self.fd, name, NEW_FOLDER)?)
    }

    /// New folders are for the agent's user only anyway.
    pub fn make_private(&self, name: &str) -> io::Result<()> {
        self.make(name)
    }

    #[allow(clippy::unnecessary_cast)] // As above.
    pub fn look(&self, name: &str) -> io::Result<Option<Found>> {
        let stat = match fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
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
        let folder = fs::fstat(&self.fd)?;
        let stat = fs::statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let shared = Mode::from_raw_mode(folder.st_mode).intersects(Mode::WGRP | Mode::WOTH);
        if shared || !is_own(folder.st_uid) || !is_own(stat.st_uid) {
            return Ok(None);
        }
        let target = fs::readlinkat(&self.fd, name, Vec::new())?;
        Ok(CStr::to_str(&target).ok().map(str::to_owned))
    }

    /// Where the link under `name` leads, as it is written in it.
    pub fn link_target(&self, name: &str) -> io::Result<Option<String>> {
        let target = fs::readlinkat(&self.fd, name, Vec::new())?;
        Ok(CStr::to_str(&target).ok().map(str::to_owned))
    }

    /// A new file only the agent's user may read.
    pub fn create(&self, name: &str) -> io::Result<File> {
        self.spare(name)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(fs::openat(&self.fd, name, flags, NEW_FILE)?.into())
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
        let fd = fs::openat(&self.fd, name, flags, Mode::empty())?;
        match FileType::from_raw_mode(fs::fstat(&fd)?.st_mode) {
            FileType::RegularFile => Ok(fd.into()),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    /// A file or link, never a folder.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        self.spare(name)?;
        Ok(fs::unlinkat(&self.fd, name, AtFlags::empty())?)
    }

    /// Takes the place of a file or link in one step.
    pub fn replace(&self, from: &str, to: &str) -> io::Result<()> {
        self.spare(to)?;
        Ok(fs::renameat(&self.fd, from, &self.fd, to)?)
    }

    /// Fails when there is anything.
    pub fn place(&self, from: &str, to: &str) -> io::Result<()> {
        self.spare(to)?;
        place_in(&self.fd, from, to)
    }

    /// [`Dir::place`] for another thread to do later.
    pub fn placer(&self, from: &str, to: &str) -> io::Result<Placer> {
        self.spare(to)?;
        Ok(Placer {
            fd: self.fd.try_clone()?,
            from: from.to_owned(),
            to: to.to_owned(),
        })
    }

    pub fn link(&self, name: &str, target: &str, _folder: bool) -> io::Result<()> {
        self.spare(name)?;
        Ok(fs::symlinkat(target, &self.fd, name)?)
    }

    /// Makes the new names in this folder durable.
    pub fn sync(&self) {
        // Best effort: some file systems refuse it for folders. The files themselves are synced.
        let _ = fs::fsync(&self.fd);
    }

    /// Owner, permissions and time of this folder itself. `made`: by a restore, which did not finish
    /// it yet.
    pub fn finish(&self, entry: &Entry, handover: Handover, made: bool) -> io::Result<Lacking> {
        let own = made && self.is_unfinished();
        if self.budget.no_links && !own && !self.may_change(entry)? {
            return Ok(Lacking {
                rights: true,
                ..Lacking::default()
            });
        }
        finish(self.fd.as_fd(), entry, handover)
    }

    /// Whether a folder that was there may get what the backup says. Whoever may write in the folder
    /// above can have given it the name of the one that was backed up: then it must neither get
    /// another owner nor let more people in.
    #[allow(clippy::unnecessary_cast)] // As above.
    fn may_change(&self, entry: &Entry) -> io::Result<bool> {
        const STICKY: RawMode = 0o1000;
        let stat = fs::fstat(&self.fd)?;
        if entry.uid != Some(stat.st_uid) {
            return Ok(false);
        }
        if !self.lent {
            return Ok(true);
        }
        let there = stat.st_mode as RawMode & 0o7777;
        let mode = entry.mode.map_or(there, |mode| mode as RawMode & 0o7777);
        let wider = mode & !there & !STICKY != 0 || there & !mode & STICKY != 0;
        Ok(!wider && entry.gid.is_none_or(|gid| gid == stat.st_gid))
    }

    /// Whether it is still as [`Dir::make`] leaves it. Then a marker in it is no trick to have
    /// the permissions of another folder changed.
    pub fn is_unfinished(&self) -> bool {
        fs::fstat(&self.fd).is_ok_and(|stat| {
            let mode = Mode::from_raw_mode(stat.st_mode) & Mode::from_raw_mode(0o777);
            stat.st_uid == rustix::process::geteuid().as_raw() && mode == NEW_FOLDER
        })
    }

    /// Whether this can be what [`Dir::make`] made a moment ago: between the two somebody could put
    /// another folder of the same owner under the name.
    pub fn is_fresh(&self) -> bool {
        if !self.budget.no_links {
            return true;
        }
        let is_empty = || {
            let mut names = fs::Dir::read_from(&self.fd)?;
            Ok::<_, Errno>(names.all(|entry| {
                entry.is_ok_and(|entry| matches!(entry.file_name().to_bytes(), b"." | b".."))
            }))
        };
        self.is_unfinished() && is_empty().unwrap_or(false)
    }

    /// Whether somebody else than root or the agent's user owns it.
    /// On Unix a folder of another user is worth the warning.
    pub fn is_exposed(&self) -> bool {
        self.is_strange()
    }

    pub fn is_strange(&self) -> bool {
        fs::fstat(&self.fd).is_ok_and(|stat| !is_own(stat.st_uid))
    }

    /// Only the time of this folder.
    pub fn finish_time(&self, entry: &Entry) -> io::Result<()> {
        Ok(fs::futimens(&self.fd, &times(entry))?)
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
        let link = fs::openat(&self.fd, name, how | OFlags::CLOEXEC, Mode::empty())?;
        let stat = fs::fstat(&link)?;
        // One with another name may be a link of somebody else, put here meanwhile.
        let shared = self.budget.no_links && stat.st_nlink > 1;
        if FileType::from_raw_mode(stat.st_mode) != FileType::Symlink || shared {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let lacking = Lacking {
            owner: give(entry, handover, |uid, gid| {
                #[cfg(target_os = "macos")]
                return fs::fchown(&link, uid, gid);
                #[cfg(not(target_os = "macos"))]
                fs::chownat(&link, "", uid, gid, AtFlags::EMPTY_PATH)
            })?,
            ..Lacking::default()
        };
        if !self.budget.no_links {
            // By name, as older kernels know no other way; a time gives nobody any rights.
            fs::utimensat(&self.fd, name, &times(entry), AtFlags::SYMLINK_NOFOLLOW)?;
            return Ok(lacking);
        }
        // Whoever may write in this folder could put another name of any file there, and by name that
        // one would get the time. So a link keeps its own where this does not work, as before Linux
        // 5.8.
        #[cfg(target_os = "macos")]
        fs::futimens(&link, &times(entry))?;
        #[cfg(not(target_os = "macos"))]
        fs::utimensat(&link, "", &times(entry), AtFlags::EMPTY_PATH)?;
        Ok(lacking)
    }

    /// Everything that can be set before the file has its name.
    pub fn finish_file(
        &self,
        file: &File,
        entry: &Entry,
        handover: Handover,
    ) -> io::Result<Lacking> {
        finish_file(file, entry, handover)
    }

    /// Everything is set already.
    pub fn finish_placed(&self, file: &File, entry: &Entry) -> io::Result<()> {
        finish_placed(file, entry)
    }

    #[cfg(test)]
    fn place_by_link(&self, from: &str, to: &str) -> io::Result<()> {
        place_by_link(&self.fd, from, to)
    }
}

/// [`Dir::finish_file`], which needs nothing of the folder.
pub fn finish_file(file: &File, entry: &Entry, handover: Handover) -> io::Result<Lacking> {
    finish(file.as_fd(), entry, handover)
}

/// [`Dir::finish_placed`], likewise.
pub fn finish_placed(_file: &File, _entry: &Entry) -> io::Result<()> {
    Ok(())
}

fn finish(file: BorrowedFd<'_>, entry: &Entry, handover: Handover) -> io::Result<Lacking> {
    // First the owner: changing it takes the special bits away.
    let mut lacking = Lacking {
        owner: give(entry, handover, |uid, gid| fs::fchown(file, uid, gid))?,
        ..Lacking::default()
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

    #[test]
    fn a_folder_is_lent_where_others_can_exchange_it() {
        const MEMBER: u32 = 54_321;
        let mut parent = fs::stat("/").unwrap();
        for (above, mode, owner, lent) in [
            (0, 0o755, MEMBER, false),
            (0, 0o755, 0, false),
            (MEMBER, 0o700, MEMBER, false),
            (MEMBER, 0o700, 0, true),
            (MEMBER, 0o700, MEMBER + 1, true),
            (0, 0o777, MEMBER, true),
            (0, 0o775, 0, true),
            (0, 0o1777, MEMBER, false),
            (MEMBER, 0o1777, 0, true),
        ] {
            (parent.st_uid, parent.st_mode) = (above, mode);
            assert_eq!(is_lent(&parent, owner), lent, "{above} {mode:o} {owner}");
        }
    }

    /// Of a folder that may be another one than was backed up nothing is opened to more people.
    #[test]
    #[allow(clippy::unnecessary_cast)]
    fn a_lent_folder_only_gets_narrower() {
        let temp = crate::testutil::TempDir::new("place-lent");
        std::fs::create_dir(temp.path().join("folder")).unwrap();
        let budget = Budget::default().without_links();
        let start = Dir::start(temp.path().to_str().unwrap(), &budget).unwrap();
        let mut dir = start.open("folder").unwrap();
        let own = fs::fstat(&dir.fd).unwrap();
        let mut entry = Entry {
            path: "/folder".into(),
            kind: hangar_backup_protocol::EntryKind::Directory,
            modified_ns: 5,
            changed_ns: None,
            mode: None,
            uid: Some(own.st_uid),
            gid: Some(own.st_gid),
            readonly: false,
            hidden: false,
            system: false,
        };
        for (there, mode, lent, changed) in [
            (0o700, 0o755, false, true),
            (0o700, 0o755, true, false),
            (0o755, 0o700, true, true),
            (0o750, 0o750, true, true),
            (0o711, 0o755, true, false),
            (0o1777, 0o777, true, false),
            (0o777, 0o1777, true, true),
        ] {
            fs::fchmod(&dir.fd, Mode::from_raw_mode(there)).unwrap();
            (dir.lent, entry.mode) = (lent, Some(mode));
            assert_eq!(
                dir.may_change(&entry).unwrap(),
                changed,
                "{there:o} {mode:o}"
            );
        }
        (dir.lent, entry.uid) = (false, Some(own.st_uid + 1));
        assert!(!dir.may_change(&entry).unwrap());
        entry.uid = None;
        assert!(!dir.may_change(&entry).unwrap());
    }

    /// Somebody puts a folder of the agent's user under the name of one that was made just now.
    #[test]
    fn a_folder_with_something_in_it_was_not_made_just_now() {
        let temp = crate::testutil::TempDir::new("place-fresh");
        let budget = Budget::default().without_links();
        let start = Dir::start(temp.path().to_str().unwrap(), &budget).unwrap();
        start.make("new").unwrap();
        let new = start.open("new").unwrap();
        assert!(new.is_fresh());
        std::fs::write(temp.path().join("new/theirs"), b"x").unwrap();
        assert!(!new.is_fresh());
        std::fs::remove_file(temp.path().join("new/theirs")).unwrap();
        fs::fchmod(&new.fd, Mode::from_raw_mode(0o755)).unwrap();
        assert!(!new.is_fresh());
    }

    /// The time goes to the link that is held; another name of a link is not touched.
    #[test]
    fn a_link_with_another_name_gets_nothing() {
        let temp = crate::testutil::TempDir::new("place-link");
        let budget = Budget::default().without_links();
        let dir = Dir::start(temp.path().to_str().unwrap(), &budget).unwrap();
        dir.link("one", "/elsewhere", false).unwrap();
        let entry = Entry {
            path: "/one".into(),
            kind: hangar_backup_protocol::EntryKind::Symlink {
                target: "/elsewhere".into(),
                folder: false,
            },
            modified_ns: 1_500_000_000_123_456_789,
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
        };
        let handover = Handover {
            owner: true,
            special: false,
        };
        dir.finish_link("one", &entry, handover).unwrap();
        let found = dir.look("one").unwrap().unwrap();
        assert_eq!(found.modified_ns, entry.modified_ns);
        if std::fs::hard_link(temp.path().join("one"), temp.path().join("two")).is_ok() {
            assert!(dir.finish_link("two", &entry, handover).is_err());
        }
    }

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
            fs::fchmod(&dir.fd, Mode::from_raw_mode(mode)).unwrap();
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
