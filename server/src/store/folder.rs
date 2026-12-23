//! Folders where somebody else may put links, such as those of the second copy on a disk or a NAS.
//!
//! Each folder is opened from the one above it and stays open, and none is entered through a link.
//! On Unix everything then goes by the open folder and not by its path, so nothing that is swapped
//! meanwhile leads elsewhere, neither in the folder nor above it. On Windows, where the server only
//! runs for development, the guard is weaker: things go by their path, links, junctions and all
//! other reparse points are refused when a folder is opened, and while it is open nobody renames or
//! deletes it. But an empty one can be turned into a junction even then.

use std::fs::File;
use std::io::{self, Read as _, Write as _};

pub use system::Folder;

/// Where a real folder or file has to be, there is something else.
#[derive(Debug, thiserror::Error)]
#[error("a link or something else lies in the place of a folder or file of the copy")]
pub struct NotReal;

impl NotReal {
    /// Whether this is why something failed.
    pub fn is(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|inner| inner.is::<Self>())
    }
}

fn not_real() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, NotReal)
}

/// `None` when it is not there.
pub fn if_there<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Folder {
    /// The bytes of a file; none when there are more than `max_bytes`.
    pub fn read(&self, name: &str, max_bytes: usize) -> io::Result<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        let file = self.open_file(name)?;
        file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
        Ok((bytes.len() <= max_bytes).then_some(bytes))
    }

    /// Writes `name` in `target`, complete or not at all, by way of `temporary` in this folder.
    pub fn write(
        &self,
        temporary: &str,
        target: &Folder,
        name: &str,
        bytes: &[u8],
    ) -> io::Result<()> {
        let mut file: File = self.create(temporary)?;
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = written.and_then(|()| self.rename(temporary, target, name)) {
            // A full disk must not stay full because of the attempt; the next round cleans up too.
            let _ = self.remove(temporary);
            return Err(error);
        }
        target.sync()
    }

    /// One that is gone already is fine.
    pub fn remove_if_there(&self, name: &str) -> io::Result<()> {
        if_there(self.remove(name)).map(drop)
    }
}

#[cfg(unix)]
mod system {
    use std::fs::File;
    use std::io;
    use std::os::fd::OwnedFd;
    use std::path::{Component, Path};

    use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
    use rustix::io::Errno;

    use super::not_real;

    pub struct Folder(OwnedFd);

    const FOLDER: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);

    /// A folder on the way to the one that is wanted. Being let through is enough there; reading it
    /// may be forbidden.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const WAY: OFlags = OFlags::PATH
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const WAY: OFlags = FOLDER;

    /// What opening says about a link, or about a file where a folder has to be.
    fn failed(error: Errno) -> io::Error {
        match error {
            Errno::LOOP | Errno::NOTDIR => not_real(),
            error => error.into(),
        }
    }

    impl Folder {
        /// `path` is absolute and has no links left in it: one that comes in between is refused.
        pub fn open(path: &Path) -> io::Result<Self> {
            let mut parts = path.components();
            if parts.next() != Some(Component::RootDir) {
                return Err(not_real());
            }
            let mut folder = fs::open("/", WAY, Mode::empty())?;
            for part in parts {
                folder =
                    fs::openat(&folder, part.as_os_str(), WAY, Mode::empty()).map_err(failed)?;
            }
            let folder = fs::openat(&folder, ".", FOLDER, Mode::empty()).map_err(failed)?;
            Ok(Self(folder))
        }

        pub fn enter(&self, name: &str) -> io::Result<Self> {
            fs::openat(&self.0, name, FOLDER, Mode::empty())
                .map(Self)
                .map_err(failed)
        }

        /// One that is there already is fine.
        pub fn make(&self, name: &str) -> io::Result<()> {
            match fs::mkdirat(&self.0, name, Mode::from_raw_mode(0o777)) {
                Ok(()) | Err(Errno::EXIST) => Ok(()),
                Err(error) => Err(error.into()),
            }
        }

        pub(super) fn open_file(&self, name: &str) -> io::Result<File> {
            // A pipe must not keep the server waiting.
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
            let file = fs::openat(&self.0, name, flags, Mode::empty()).map_err(failed)?;
            let file = File::from(file);
            match file.metadata()?.is_file() {
                true => Ok(file),
                false => Err(not_real()),
            }
        }

        pub(super) fn create(&self, name: &str) -> io::Result<File> {
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let file = fs::openat(&self.0, name, flags, Mode::from_raw_mode(0o666))?;
            Ok(File::from(file))
        }

        pub(super) fn rename(&self, from: &str, target: &Self, name: &str) -> io::Result<()> {
            Ok(fs::renameat(&self.0, from, &target.0, name)?)
        }

        pub fn remove(&self, name: &str) -> io::Result<()> {
            Ok(fs::unlinkat(&self.0, name, AtFlags::empty())?)
        }

        pub fn is_file(&self, name: &str) -> io::Result<bool> {
            let found = fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
            Ok(FileType::from_raw_mode(found.st_mode) == FileType::RegularFile)
        }

        /// Every name in it that is text; the server writes no other.
        pub fn names(&self) -> io::Result<Vec<String>> {
            let mut names = Vec::new();
            for entry in Dir::read_from(&self.0)? {
                if let Ok(name) = entry?.file_name().to_str() {
                    if name != "." && name != ".." {
                        names.push(name.to_owned());
                    }
                }
            }
            Ok(names)
        }

        /// Makes new names in it durable.
        pub fn sync(&self) -> io::Result<()> {
            Ok(fs::fsync(&self.0)?)
        }
    }
}

#[cfg(windows)]
mod system {
    use std::fs::{self, File, Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use std::path::{Path, PathBuf};

    use super::not_real;

    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    /// Reading and writing, but not renaming or deleting it.
    const SHARE_READ_WRITE: u32 = 1 | 2;

    pub struct Folder {
        path: PathBuf,
        /// While it is open nobody puts anything else in its place.
        _held: File,
    }

    fn is_link(found: &Metadata) -> bool {
        found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    impl Folder {
        /// `path` has no links left in it.
        pub fn open(path: &Path) -> io::Result<Self> {
            let held = OpenOptions::new()
                .read(true)
                .share_mode(SHARE_READ_WRITE)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)?;
            let found = held.metadata()?;
            if is_link(&found) || !found.is_dir() {
                return Err(not_real());
            }
            Ok(Self {
                path: path.to_owned(),
                _held: held,
            })
        }

        pub fn enter(&self, name: &str) -> io::Result<Self> {
            Self::open(&self.path.join(name))
        }

        /// One that is there already is fine.
        pub fn make(&self, name: &str) -> io::Result<()> {
            match fs::create_dir(self.path.join(name)) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
                _ => Ok(()),
            }
        }

        pub(super) fn open_file(&self, name: &str) -> io::Result<File> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))?;
            let found = file.metadata()?;
            match found.is_file() && !is_link(&found) {
                true => Ok(file),
                false => Err(not_real()),
            }
        }

        pub(super) fn create(&self, name: &str) -> io::Result<File> {
            File::create_new(self.path.join(name))
        }

        pub(super) fn rename(&self, from: &str, target: &Self, name: &str) -> io::Result<()> {
            fs::rename(self.path.join(from), target.path.join(name))
        }

        pub fn remove(&self, name: &str) -> io::Result<()> {
            fs::remove_file(self.path.join(name))
        }

        pub fn is_file(&self, name: &str) -> io::Result<bool> {
            let found = fs::symlink_metadata(self.path.join(name))?;
            Ok(found.is_file() && !is_link(&found))
        }

        /// Every name in it that is text; the server writes no other.
        pub fn names(&self) -> io::Result<Vec<String>> {
            let mut names = Vec::new();
            for entry in fs::read_dir(&self.path)? {
                names.extend(entry?.file_name().into_string().ok());
            }
            Ok(names)
        }

        /// NTFS keeps names in its journal.
        pub fn sync(&self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt as _};
    use std::path::Path;

    use super::*;

    /// The path was looked at a moment before; then somebody put a link in the place of a folder
    /// above the one of the copy.
    #[test]
    fn a_folder_above_that_became_a_link_is_not_followed() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp/folder-above");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("disk/share/copy")).unwrap();
        fs::create_dir_all(root.join("server/copy")).unwrap();
        fs::write(root.join("server/copy/master.key"), b"key").unwrap();
        let root = fs::canonicalize(root).unwrap();
        let path = root.join("disk/share/copy");
        Folder::open(&path).unwrap();
        // Being let through is enough above it.
        let share = root.join("disk/share");
        fs::set_permissions(&share, fs::Permissions::from_mode(0o111)).unwrap();
        let through = Folder::open(&path);
        fs::set_permissions(&share, fs::Permissions::from_mode(0o755)).unwrap();
        #[cfg(target_os = "linux")]
        through.unwrap();
        #[cfg(not(target_os = "linux"))]
        drop(through);

        fs::rename(&share, root.join("aside")).unwrap();
        symlink(root.join("server"), &share).unwrap();
        assert!(
            fs::metadata(path.join("master.key")).is_ok(),
            "the link leads there"
        );
        let refused = Folder::open(&path).err().unwrap();
        assert!(NotReal::is(&refused), "{refused:?}");
        assert!(Folder::open(Path::new("copy")).is_err(), "not absolute");
    }
}
