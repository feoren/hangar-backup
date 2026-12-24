//! Looks at, lists and opens what a backup reads only where the path of the job leads. Between two
//! steps somebody may exchange a folder for a link. An agent with system rights would then read what
//! that person may not, and keep it as if it lay in their folder.
//!
//! No link is followed from the path of the job on downwards. One above it is, when it belongs to the
//! system, an administrator or the agent's own user: a path of a job may lead through the folder of
//! a user, who could put a link to anywhere into it, long before the backup.

use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
use crate::numbers::ChangeTime;
use crate::numbers::{self, Known, Numbers};
use crate::read::Failure;

/// Links on the way to the path of a job; more are a circle.
const MAX_LINKS: u32 = 40;

/// The path of a job that is being read.
pub struct Within {
    root: PathBuf,
    place: system::Place,
    /// The file systems met on the way, by device.
    known: Known,
    #[cfg(unix)]
    times: Known<ChangeTime>,
}

/// What a folder holds. With an error it is not everything.
pub type Names = (Vec<OsString>, Option<io::Error>);

impl Within {
    /// `root`: a file, a folder or a link, which is then not followed.
    pub fn new(root: &Path) -> Result<Self, Failure> {
        Ok(Self {
            root: root.to_owned(),
            place: system::Place::new(root)?,
            known: Known::default(),
            #[cfg(unix)]
            times: Known::default(),
        })
    }

    /// Whether the change time of the entry at `path` (whose `meta` came from [`Within::look`])
    /// can be relied on. Asked once per device. Windows says so with each time it gives.
    pub fn keeps_change_time_at(&self, path: &Path, meta: &Metadata) -> bool {
        #[cfg(unix)]
        {
            let ask = || match self.below(path) {
                Ok(below) => self.place.change_time(path, &below),
                Err(_) => ChangeTime::Borrowed,
            };
            self.times.of(numbers::device(meta), ask) == ChangeTime::Own
        }
        #[cfg(not(unix))]
        {
            let _ = (path, meta);
            true
        }
    }

    /// As [`Within::keeps_change_time_at`], for a file that is open.
    pub fn keeps_change_time_of(&self, file: &File, meta: &Metadata) -> bool {
        #[cfg(unix)]
        {
            let ask = || ChangeTime::of_fd(file);
            self.times.of(numbers::device(meta), ask) == ChangeTime::Own
        }
        #[cfg(not(unix))]
        {
            let _ = (file, meta);
            true
        }
    }

    /// What the file system of the entry at `path` (whose `meta` came from [`Within::look`])
    /// promises about its numbers. Asked once per device.
    pub fn numbers_at(&self, path: &Path, meta: &Metadata) -> Numbers {
        self.known
            .of(numbers::device(meta), || self.place_numbers(path))
    }

    /// As [`Within::numbers_at`], for a file that is open: asked of the file itself.
    pub fn numbers_of(&self, file: &File, meta: &Metadata) -> Numbers {
        self.known
            .of(numbers::device(meta), || Numbers::of_file(file))
    }

    fn place_numbers(&self, path: &Path) -> Numbers {
        match self.below(path) {
            Ok(below) => self.place.numbers(path, &below),
            Err(_) => Numbers::Lasting,
        }
    }

    /// For a test that cannot wait for the real time.
    #[cfg(all(windows, test))]
    pub fn patience(mut self, patience: std::time::Duration, budget: std::time::Duration) -> Self {
        self.place.patience = patience;
        self.place.budget = budget;
        self
    }

    /// What `path` is itself, also when it is a link.
    pub fn look(&self, path: &Path) -> Result<Metadata, Failure> {
        self.place.look(path, &self.below(path)?)
    }

    pub fn names(&self, path: &Path) -> Result<Names, Failure> {
        self.place.names(path, &self.below(path)?)
    }

    /// Where a link leads.
    pub fn target(&self, path: &Path) -> Result<PathBuf, Failure> {
        self.place.target(path, &self.below(path)?)
    }

    /// The file or folder itself, opened for its attributes only, and where the system says it lies,
    /// which is where the path of the job leads and nowhere else. Whoever needs the real name of
    /// something (a shadow copy is looked up by it) must get it here and not from a path that
    /// anybody may have turned into a link by now.
    #[cfg(windows)]
    pub fn real(&self, path: &Path) -> Result<(File, PathBuf), Failure> {
        self.place.real(path, &self.below(path)?)
    }

    /// Never follows a link and never waits for a pipe.
    pub fn open(&self, path: &Path) -> Result<File, Failure> {
        self.place.open(path, &self.below(path)?)
    }

    /// The names that lead from the path of the job to this one.
    fn below<'a>(&self, path: &'a Path) -> Result<Vec<&'a OsStr>, Failure> {
        let below = path.strip_prefix(&self.root);
        let parts = below.map_err(|_| Failure::Swapped)?.components();
        let names = parts.map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(Failure::Swapped),
        });
        names.collect()
    }
}

/// Puts the names of a path on a stack, so that the first is taken first.
fn stack(ahead: &mut Vec<OsString>, path: &Path) {
    for part in path.components().rev() {
        match part {
            Component::Normal(name) => ahead.push(name.to_owned()),
            Component::ParentDir => ahead.push("..".into()),
            _ => {}
        }
    }
}

#[cfg(unix)]
mod system {
    use std::cell::RefCell;
    use std::ffi::{OsStr, OsString};
    use std::fs::{File, Metadata};
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};
    use rustix::io::Errno;

    use super::{stack, Names, MAX_LINKS};
    use crate::numbers::{ChangeTime, Numbers};
    use crate::read::Failure;
    #[cfg(any(not(target_os = "linux"), test))]
    use crate::read::{file_id, id_of};

    /// On the way somebody needs only the right to pass.
    #[cfg(target_os = "linux")]
    const PASS: OFlags = OFlags::PATH;
    #[cfg(not(target_os = "linux"))]
    const PASS: OFlags = OFlags::RDONLY;

    /// Looks again when something else has the name now, as with editors that replace a file.
    #[cfg(not(target_os = "linux"))]
    const LOOKS: u32 = 3;

    pub struct Place {
        /// The folder the path of the job is in, and its name there; the root folder is in itself.
        above: Rc<OwnedFd>,
        name: Option<OsString>,
        /// The folder of the last look: most of the time the next one is in it too.
        near: RefCell<Option<(PathBuf, Rc<OwnedFd>)>>,
        /// Without `O_PATH` the look needs the file system of every folder.
        #[cfg(not(target_os = "linux"))]
        known: crate::numbers::Known,
    }

    impl Place {
        pub fn new(root: &Path) -> Result<Self, Failure> {
            Ok(Self {
                above: Rc::new(way(root.parent().unwrap_or(root))?),
                name: root.file_name().map(OsStr::to_owned),
                near: RefCell::new(None),
                #[cfg(not(target_os = "linux"))]
                known: crate::numbers::Known::default(),
            })
        }

        /// The folder that holds the last name, opened one after the other from the one above, and
        /// that name.
        fn folder<'a>(&'a self, below: &[&'a OsStr]) -> Result<(Rc<OwnedFd>, &'a OsStr), Failure> {
            let mut names: Vec<&OsStr> = self.name.as_deref().into_iter().collect();
            names.extend(below);
            let last = names.pop().unwrap_or(OsStr::new("."));
            let path: PathBuf = names.iter().collect();
            if let Some((near, folder)) = &*self.near.borrow() {
                if *near == path {
                    return Ok((folder.clone(), last));
                }
            }
            let mut folder = self.above.clone();
            for name in names {
                folder = Rc::new(enter(&folder, name).map_err(failure)?);
            }
            *self.near.borrow_mut() = Some((path, folder.clone()));
            Ok((folder, last))
        }

        /// The entry is opened without following a link and asked through that handle, so what is
        /// returned is what lies in the folder and not what a path leads to by now.
        #[cfg(target_os = "linux")]
        pub fn look(&self, _path: &Path, below: &[&OsStr]) -> Result<Metadata, Failure> {
            let (folder, name) = self.folder(below)?;
            let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let entry = fs::openat(&*folder, name, flags, Mode::empty()).map_err(failure)?;
            Ok(File::from(entry).metadata()?)
        }

        /// As [`Place::numbers`], for the change time.
        #[cfg(target_os = "linux")]
        pub fn change_time(&self, _path: &Path, below: &[&OsStr]) -> ChangeTime {
            let Ok((folder, name)) = self.folder(below) else {
                return ChangeTime::Borrowed;
            };
            let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let entry = fs::openat(&*folder, name, flags, Mode::empty());
            entry.map_or(ChangeTime::Borrowed, ChangeTime::of_fd)
        }

        #[cfg(not(target_os = "linux"))]
        pub fn change_time(&self, path: &Path, _below: &[&OsStr]) -> ChangeTime {
            ChangeTime::of_path(path)
        }

        /// The file system that holds the entry, asked through a handle on it.
        #[cfg(target_os = "linux")]
        pub fn numbers(&self, _path: &Path, below: &[&OsStr]) -> Numbers {
            let Ok((folder, name)) = self.folder(below) else {
                return Numbers::Lasting;
            };
            let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match fs::openat(&*folder, name, flags, Mode::empty()) {
                Ok(entry) => Numbers::of_fd(entry),
                Err(_) => Numbers::Lasting,
            }
        }

        #[cfg(not(target_os = "linux"))]
        pub fn numbers(&self, path: &Path, _below: &[&OsStr]) -> Numbers {
            Numbers::of_path(path)
        }

        /// Without `O_PATH` the entry is looked at twice, by name in the folder and by path, and
        /// the two must agree.
        #[cfg(not(target_os = "linux"))]
        pub fn look(&self, path: &Path, below: &[&OsStr]) -> Result<Metadata, Failure> {
            let (folder, name) = self.folder(below)?;
            for _ in 0..LOOKS {
                let stat = fs::statat(&*folder, name, AtFlags::SYMLINK_NOFOLLOW);
                let stat = stat.map_err(failure)?;
                // The standard library makes its own only from a path. That may lead elsewhere by
                // now, but not to the same file.
                let meta = std::fs::symlink_metadata(path)?;
                let device = crate::numbers::device(&meta);
                let numbers = self.known.of(device, || Numbers::of_fd(&*folder));
                if agrees(&meta, &stat, numbers) {
                    return Ok(meta);
                }
            }
            Err(Failure::Swapped)
        }

        pub fn names(&self, _path: &Path, below: &[&OsStr]) -> Result<Names, Failure> {
            let (folder, name) = self.folder(below)?;
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let opened = fs::openat(&*folder, name, flags, Mode::empty()).map_err(failure)?;
            let mut names = Vec::new();
            for entry in Dir::new(opened).map_err(failure)? {
                match entry {
                    Ok(entry) => match entry.file_name().to_bytes() {
                        b"." | b".." => {}
                        name => names.push(OsStr::from_bytes(name).to_owned()),
                    },
                    Err(error) => return Ok((names, Some(error.into()))),
                }
            }
            Ok((names, None))
        }

        pub fn target(&self, _path: &Path, below: &[&OsStr]) -> Result<PathBuf, Failure> {
            let (folder, name) = self.folder(below)?;
            read_link(&folder, name)
        }

        pub fn open(&self, _path: &Path, below: &[&OsStr]) -> Result<File, Failure> {
            let (folder, name) = self.folder(below)?;
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file = fs::openat(&*folder, name, flags, Mode::empty()).map_err(failure)?;
            Ok(file.into())
        }
    }

    fn enter(folder: &OwnedFd, name: &OsStr) -> Result<OwnedFd, Errno> {
        let flags = PASS | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        fs::openat(folder, name, flags, Mode::empty())
    }

    fn read_link(folder: &OwnedFd, name: &OsStr) -> Result<PathBuf, Failure> {
        let target = fs::readlinkat(folder, name, Vec::new()).map_err(failure)?;
        Ok(OsString::from_vec(target.into_bytes()).into())
    }

    fn top() -> Result<OwnedFd, Failure> {
        let flags = PASS | OFlags::DIRECTORY | OFlags::CLOEXEC;
        fs::open("/", flags, Mode::empty()).map_err(failure)
    }

    /// Opens a folder from the top, with every link on the way looked at first.
    fn way(path: &Path) -> Result<OwnedFd, Failure> {
        let mut ahead = Vec::new();
        stack(&mut ahead, path);
        let mut folder = top()?;
        let mut links = 0;
        while let Some(name) = ahead.pop() {
            match enter(&folder, &name) {
                Ok(next) => folder = next,
                // A link, or no folder.
                Err(error @ (Errno::LOOP | Errno::NOTDIR)) => {
                    let link = fs::statat(&folder, &name, AtFlags::SYMLINK_NOFOLLOW);
                    let link = link.map_err(failure)?;
                    if FileType::from_raw_mode(link.st_mode) != FileType::Symlink {
                        return Err(Failure::Io(error.into()));
                    }
                    links += 1;
                    let agent = rustix::process::geteuid().as_raw();
                    let holder = fs::fstat(&folder).map_err(failure)?;
                    if links > MAX_LINKS || !is_trusted(agent, &holder, &link) {
                        return Err(Failure::StrangeLink);
                    }
                    let target = read_link(&folder, &name)?;
                    if target.has_root() {
                        folder = top()?;
                    }
                    stack(&mut ahead, &target);
                }
                Err(error) => return Err(failure(error)),
            }
        }
        Ok(folder)
    }

    /// Whether `meta`, looked up by path, describes what `stat` saw in the folder. Where the file
    /// system makes its numbers up, the two looks give different ones and only the device is left
    /// of the identity: then the kind, the permissions and the owner must agree as well, so that a
    /// path that leads elsewhere by now never lends them to the name.
    #[allow(clippy::unnecessary_cast)] // The types of these differ between the systems.
    #[cfg(any(not(target_os = "linux"), test))]
    fn agrees(meta: &Metadata, stat: &Stat, numbers: Numbers) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        let seen = id_of(stat.st_dev as u64, stat.st_ino as u64, numbers);
        file_id(meta, numbers) == Some(seen)
            && (numbers == Numbers::Lasting
                || (meta.mode() == stat.st_mode as u32
                    && meta.uid() == stat.st_uid as u32
                    && meta.gid() == stat.st_gid as u32))
    }

    /// Whether nobody else could have put this link into this folder. An agent without the rights of
    /// root reads nothing through it that its user may not.
    fn is_trusted(agent: u32, folder: &Stat, link: &Stat) -> bool {
        let shared = Mode::from_raw_mode(folder.st_mode).intersects(Mode::WGRP | Mode::WOTH);
        agent != 0 || (folder.st_uid == 0 && link.st_uid == 0 && !shared)
    }

    fn failure(error: Errno) -> Failure {
        match error {
            Errno::NOENT => Failure::Gone,
            // A link, or no folder any more.
            Errno::LOOP | Errno::NOTDIR => Failure::Swapped,
            other => Failure::Io(other.into()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::testutil::TempDir;

        #[test]
        fn without_lasting_numbers_another_file_must_still_differ_in_kind_or_rights() {
            use std::os::unix::fs::PermissionsExt as _;
            let dir = TempDir::new("within-agrees");
            let (own, other, folder) = (
                dir.path().join("own"),
                dir.path().join("other"),
                dir.path().join("folder"),
            );
            std::fs::write(&own, "own").unwrap();
            std::fs::write(&other, "other").unwrap();
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o600)).unwrap();
            let meta = std::fs::symlink_metadata(&own).unwrap();
            for numbers in [Numbers::Lasting, Numbers::Unreliable] {
                assert!(agrees(&meta, &fs::lstat(&own).unwrap(), numbers));
                assert!(!agrees(&meta, &fs::lstat(&other).unwrap(), numbers));
                assert!(!agrees(&meta, &fs::lstat(&folder).unwrap(), numbers));
            }
        }

        #[test]
        fn root_follows_only_links_nobody_else_could_have_put_there() {
            let dir = TempDir::new("within-trust");
            std::os::unix::fs::symlink("/etc", dir.path().join("link")).unwrap();
            let mut folder = fs::stat(dir.path()).unwrap();
            let mut link = fs::lstat(dir.path().join("link")).unwrap();
            (folder.st_uid, folder.st_mode) = (0, 0o40755);
            link.st_uid = 0;
            assert!(is_trusted(0, &folder, &link));
            for (folder_owner, mode, link_owner) in [
                (0, 0o40777, 0),
                (0, 0o40775, 0),
                (7, 0o40755, 0),
                (0, 0o40755, 7),
            ] {
                (folder.st_uid, folder.st_mode) = (folder_owner, mode);
                link.st_uid = link_owner;
                assert!(!is_trusted(0, &folder, &link));
                assert!(is_trusted(7, &folder, &link));
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use std::ffi::OsStr;
    use std::fs::{File, Metadata, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::{Component, Path, PathBuf, Prefix};
    use std::sync::atomic::AtomicU64;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, READ_CONTROL, SECURITY_IDENTIFICATION,
    };

    use super::{stack, Names, MAX_LINKS};
    use crate::read::Failure;
    use crate::real::{
        bounded_in, is_link_trusted, lies_in, link_target, list, real_path, BUDGET, PATIENCE,
    };

    /// Everything opened says itself where it lies, and that has to be where it was asked for.
    pub struct Place {
        /// Where the path of the job really lies.
        root: PathBuf,
        /// How long opening a file may wait for a program that holds it back with an oplock.
        pub patience: Duration,
        /// How long all of them together may wait while this path is read: somebody with many such
        /// files would otherwise hold up the run for hours, one open after the other.
        pub budget: Duration,
        /// What was waited in vain so far, in nanoseconds.
        spent: AtomicU64,
    }

    impl Place {
        fn of(root: PathBuf) -> Self {
            Self {
                root,
                patience: PATIENCE,
                budget: BUDGET,
                spent: AtomicU64::new(0),
            }
        }

        pub fn new(root: &Path) -> Result<Self, Failure> {
            let Some(parent) = root.parent() else {
                let root = real_path(&only_look().open(root)?)?;
                return Ok(Self::of(root));
            };
            let above = way(parent)?;
            let root = real_path(&itself().open(root)?)?;
            match lies_in(&root, &above) || is_share(&above) {
                true => Ok(Self::of(root)),
                false => Err(Failure::Swapped),
            }
        }

        /// Windows keeps no file numbers that are compared.
        pub fn numbers(&self, _path: &Path, _below: &[&OsStr]) -> crate::numbers::Numbers {
            crate::numbers::Numbers::Lasting
        }

        fn check(&self, file: &File, below: &[&OsStr]) -> Result<(), Failure> {
            let real = real_path(file)?;
            let there = match below.split_last() {
                None => real == self.root,
                // The folders on the way have the names that listing them gave.
                Some((_, folders)) => {
                    let mut above = self.root.clone();
                    above.extend(folders);
                    lies_in(&real, &above)
                }
            };
            match there {
                true => Ok(()),
                false => Err(Failure::Swapped),
            }
        }

        pub fn look(&self, path: &Path, below: &[&OsStr]) -> Result<Metadata, Failure> {
            let file = match itself().open(path) {
                Ok(file) => file,
                // The system keeps a few files to itself, such as its swap file. What their folder
                // says about them has to do, once that is where it should be.
                Err(error) if is(&error, &[ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION]) => {
                    if let (Some(parent), Some((_, folders))) = (path.parent(), below.split_last())
                    {
                        self.check(&itself().open(parent)?, folders)?;
                    }
                    return Ok(std::fs::symlink_metadata(path)?);
                }
                Err(error) => return Err(error.into()),
            };
            self.check(&file, below)?;
            Ok(file.metadata()?)
        }

        pub fn names(&self, path: &Path, below: &[&OsStr]) -> Result<Names, Failure> {
            let folder = OpenOptions::new()
                .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)?;
            self.check(&folder, below)?;
            Ok(list(&folder))
        }

        pub fn target(&self, path: &Path, below: &[&OsStr]) -> Result<PathBuf, Failure> {
            let link = itself().open(path)?;
            self.check(&link, below)?;
            Ok(link_target(&link)?)
        }

        pub fn real(&self, path: &Path, below: &[&OsStr]) -> Result<(File, PathBuf), Failure> {
            let file = itself().open(path)?;
            self.check(&file, below)?;
            let real = real_path(&file)?;
            Ok((file, real))
        }

        pub fn open(&self, path: &Path, below: &[&OsStr]) -> Result<File, Failure> {
            // Should it be somebody's pipe by now, they must not act in the name of the agent.
            let opened = bounded_in(self.patience, self.budget, &self.spent, || {
                OpenOptions::new()
                    .read(true)
                    .security_qos_flags(SECURITY_IDENTIFICATION)
                    .open(path)
            });
            let file = opened?;
            self.check(&file, below)?;
            Ok(file)
        }
    }

    fn is(error: &std::io::Error, codes: &[u32]) -> bool {
        let code = error.raw_os_error().map(i32::cast_unsigned);
        code.is_some_and(|code| codes.contains(&code))
    }

    /// Follows a link.
    fn only_look() -> OpenOptions {
        let mut options = OpenOptions::new();
        options
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        options
    }

    /// What has the name itself.
    fn itself() -> OpenOptions {
        let mut options = only_look();
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        options
    }

    /// The server of a share resolves what it likes, and the names may change on the way.
    fn is_share(real: &Path) -> bool {
        match real.components().next() {
            Some(Component::Prefix(prefix)) => {
                matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
            }
            _ => false,
        }
    }

    /// The drive or share a path begins at.
    fn top(path: &Path) -> PathBuf {
        path.ancestors().last().unwrap_or(path).to_owned()
    }

    /// Where a folder really lies, with every link on the way looked at first.
    fn way(path: &Path) -> Result<PathBuf, Failure> {
        let mut ahead = Vec::new();
        stack(&mut ahead, path);
        // The same folder twice: `at` can be opened, `real` is how the system names it.
        let mut at = top(path);
        let mut real = real_path(&only_look().open(&at)?)?;
        let mut links = 0;
        while let Some(name) = ahead.pop() {
            // Only from a link: the path of a job has none.
            if name == ".." {
                at.pop();
                real = real_path(&itself().open(&at)?)?;
                continue;
            }
            let next = at.join(&name);
            let opened = match itself().open(&next) {
                Ok(opened) => opened,
                // Passing needs less than looking. If it is a link, what comes next lies elsewhere
                // and is refused.
                Err(error) if is(&error, &[ERROR_ACCESS_DENIED]) => {
                    (at, real) = (next, real.join(&name));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if !opened.metadata()?.is_symlink() {
                let found = real_path(&opened)?;
                if !lies_in(&found, &real) && !is_share(&real) {
                    return Err(Failure::Swapped);
                }
                (at, real) = (next, found);
                continue;
            }
            links += 1;
            // Everything about the link comes from this handle: the path may have another one by now.
            let link = itself()
                .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
                .open(&next)?;
            if !lies_in(&real_path(&link)?, &real) && !is_share(&real) {
                return Err(Failure::Swapped);
            }
            if links > MAX_LINKS || !link.metadata()?.is_symlink() || !is_link_trusted(&link)? {
                return Err(Failure::StrangeLink);
            }
            let target = link_target(&link)?;
            if target.has_root() {
                // One without a drive means the same drive.
                at = top(&at.join(&target));
                real = real_path(&only_look().open(&at)?)?;
            }
            stack(&mut ahead, &target);
        }
        Ok(real)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Read as _;

    use super::*;
    use crate::testutil::TempDir;

    fn content(opened: Result<File, Failure>) -> String {
        let mut text = String::new();
        match opened {
            Ok(mut file) => file.read_to_string(&mut text).unwrap(),
            Err(Failure::Swapped) => return "swapped".into(),
            Err(Failure::Gone) => return "gone".into(),
            Err(_) => return "failed".into(),
        };
        text
    }

    /// Turns the folder `at` into a link to `target`, as somebody without any rights can.
    fn exchange(at: &Path, target: &Path) {
        fs::rename(at, at.with_extension("old")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, at).unwrap();
        #[cfg(windows)]
        {
            let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J", &plain(at), &plain(target)])
                .output()
                .unwrap();
            assert!(made.status.success());
        }
    }

    /// A folder `root` with `a/b/file` and `top`, and a folder `secret` that looks like `a`.
    fn tree(name: &str) -> (TempDir, PathBuf) {
        let dir = TempDir::new(name);
        let root = dir.path().join("root");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(dir.path().join("secret/b")).unwrap();
        fs::write(root.join("a/b/file"), "own").unwrap();
        fs::write(root.join("top"), "top").unwrap();
        fs::write(dir.path().join("secret/b/file"), "secret").unwrap();
        fs::write(dir.path().join("secret/top"), "secret").unwrap();
        (dir, root)
    }

    #[test]
    fn a_file_behind_an_exchanged_folder_is_not_read() {
        let (dir, root) = tree("within");
        let within = Within::new(&root).ok().unwrap();
        let file = root.join("a/b/file");
        assert_eq!(content(within.open(&file)), "own");
        assert_eq!(content(within.open(&root.join("top"))), "top");
        assert_eq!(content(within.open(&root.join("a/none"))), "gone");
        let outside = dir.path().join("secret/b/file");
        assert_eq!(content(within.open(&outside)), "swapped");

        exchange(&root.join("a"), &dir.path().join("secret"));
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "secret",
            "the attack works"
        );
        assert_eq!(content(within.open(&file)), "swapped");
        assert_eq!(content(within.open(&root.join("top"))), "top");
    }

    #[test]
    fn nothing_is_seen_behind_an_exchanged_folder() {
        let (dir, root) = tree("within-names");
        let within = Within::new(&root).ok().unwrap();
        let names = |path: &Path| {
            let (mut names, error) = within.names(path).ok()?;
            assert!(error.is_none());
            names.sort();
            Some(names)
        };
        assert_eq!(names(&root.join("a/b")).unwrap(), ["file"]);
        assert_eq!(names(&root).unwrap(), ["a", "top"]);
        assert!(within.look(&root).ok().unwrap().is_dir());
        let file = root.join("a/b/file");
        assert!(within.look(&file).ok().unwrap().is_file());
        // The next look begins elsewhere, so nothing is left open from this one.
        assert!(within.look(&root.join("top")).ok().unwrap().is_file());

        exchange(&root.join("a"), &dir.path().join("secret"));
        assert!(names(&root.join("a")).is_none());
        assert!(names(&root.join("a/b")).is_none());
        assert!(matches!(within.look(&file), Err(Failure::Swapped)));
        let link = root.join("a");
        assert!(within.look(&link).ok().unwrap().is_symlink());
        let target = within.target(&link).ok().unwrap();
        assert!(target.ends_with("secret"), "{target:?}");
    }

    /// Whoever owns the folder above can exchange the path of the job itself.
    #[test]
    fn the_path_of_the_job_is_not_followed_itself() {
        let (dir, root) = tree("within-root");
        let before = Within::new(&root).ok().unwrap();
        exchange(&root, &dir.path().join("secret"));
        for within in [before, Within::new(&root).ok().unwrap()] {
            assert_eq!(content(within.open(&root.join("top"))), "swapped");
            assert!(within.names(&root).is_err());
        }
    }

    #[test]
    fn a_folder_is_listed_completely() {
        let dir = TempDir::new("within-many");
        for n in 0..3000 {
            fs::write(dir.path().join(format!("a name of some length {n}")), "").unwrap();
        }
        let within = Within::new(dir.path()).ok().unwrap();
        let (names, error) = within.names(dir.path()).ok().unwrap();
        assert!(error.is_none());
        let names: std::collections::HashSet<_> = names.into_iter().collect();
        assert_eq!(names.len(), 3000);
        let empty = dir.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let (names, error) = within.names(&empty).ok().unwrap();
        assert!(names.is_empty() && error.is_none());
    }

    #[test]
    fn a_link_of_ones_own_above_the_path_of_the_job_is_followed() {
        let dir = TempDir::new("within-above");
        fs::create_dir_all(dir.path().join("real/folder")).unwrap();
        fs::write(dir.path().join("real/folder/file"), "own").unwrap();
        for name in ["way", "circle"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        exchange(&dir.path().join("way"), &dir.path().join("real"));
        let root = dir.path().join("way/folder");
        let file = root.join("file");
        for job in [&root, &file] {
            let within = Within::new(job).ok().unwrap();
            assert_eq!(content(within.open(&file)), "own");
        }
        let circle = dir.path().join("circle");
        exchange(&circle, &circle);
        assert!(matches!(
            Within::new(&circle.join("folder")),
            Err(Failure::StrangeLink)
        ));
    }

    /// The whole drive as the path of a job.
    #[test]
    fn the_top_is_a_path_like_any_other() {
        let dir = TempDir::new("within-top");
        let top = dir.path().ancestors().last().unwrap();
        fs::write(dir.path().join("file"), "own").unwrap();
        let within = Within::new(top).ok().unwrap();
        assert!(within.look(top).ok().unwrap().is_dir());
        assert!(!within.names(top).ok().unwrap().0.is_empty());
        assert_eq!(content(within.open(&dir.path().join("file"))), "own");
    }
}
