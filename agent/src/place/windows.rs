//! Open folders on Windows. Opened without sharing deletion, so nobody can move or delete a folder
//! while the restore is in it, and the whole paths below stay true.

use std::fs::{self, File, FileTimes, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::{symlink_dir, symlink_file, MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hangar_backup_protocol::Entry;
use windows_sys::Win32::Foundation::{LocalFree, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FileBasicInfo, FindClose, FindFirstFileW, MoveFileExW,
    SetFileInformationByHandle, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FILE_BASIC_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, WIN32_FIND_DATAW,
};

use super::{Found, Handover, Kind, Lacking};
use crate::paths;
use crate::read::modified_ns;

/// The name on the disk, which is one of its folder's own: a file also answers to other cases.
pub type Key = String;

/// Everything for the system, the administrators and whoever owns it, passed on to what is made
/// inside; nothing from the folder above.
const PRIVATE: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";

pub struct Dir {
    path: PathBuf,
    /// Only held.
    _handle: File,
}

impl Dir {
    pub fn start(start: &str) -> io::Result<Self> {
        Self::hold(paths::to_system(start))
    }

    /// Fails for a link, also for a junction.
    fn hold(path: PathBuf) -> io::Result<Self> {
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let meta = handle.metadata()?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self {
            path,
            _handle: handle,
        })
    }

    pub fn open(&self, name: &str) -> io::Result<Self> {
        Self::hold(self.path.join(name))
    }

    pub fn make(&self, name: &str) -> io::Result<()> {
        fs::create_dir(self.path.join(name))
    }

    /// A folder only the agent's user and the administrators may enter. Below `C:/` Windows would
    /// let every user of the computer change what is in a new folder. On a share the other computer
    /// says who may do what.
    pub fn make_private(&self, name: &str) -> io::Result<()> {
        let path = self.path.join(name);
        if path.as_os_str().to_string_lossy().starts_with(r"\\?\UNC\") {
            return fs::create_dir(path);
        }
        let text = wide(Path::new(PRIVATE));
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: the text ends with a zero, `descriptor` outlives the call, and the size may be
        // left out.
        let parsed = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                ptr::null_mut(),
            )
        };
        if parsed == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let path = wide(&path);
        // SAFETY: the path ends with a zero, and the attributes and their descriptor, which the
        // system has just made, outlive the call.
        let made = unsafe { CreateDirectoryW(path.as_ptr(), &raw const attributes) };
        let result = match made {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        };
        // SAFETY: the system allocated it above, and nothing uses it any more.
        unsafe { LocalFree(descriptor) };
        result
    }

    pub fn look(&self, name: &str) -> io::Result<Option<Found>> {
        let path = self.path.join(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let kind = if meta.file_type().is_symlink() {
            Kind::Link
        } else if meta.is_dir() {
            Kind::Folder
        } else if meta.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let real = real_name(&path)?;
        Ok(Some(Found {
            kind,
            short: !same_name(&real, name),
            key: real,
            linked: false,
            modified_ns: modified_ns(&meta),
            // Who owns it says little here: what counts are access lists.
            stranger: None,
        }))
    }

    /// Whose link it is takes more than the standard library, so none is followed. Whoever wants
    /// to restore there names the real folder.
    pub fn trusted_link(&self, _name: &str) -> io::Result<Option<String>> {
        Ok(None)
    }

    pub fn create(&self, name: &str) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join(name))
    }

    /// A file or link, never a folder.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        let path = self.path.join(name);
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() && meta.file_attributes() & 0x10 != 0 {
            return fs::remove_dir(path);
        }
        fs::remove_file(path)
    }

    /// Takes the place of a file or link in one step.
    pub fn replace(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (self.path.join(from), self.path.join(to));
        let Err(error) = fs::rename(&from, &to) else {
            return Ok(());
        };
        // Windows does not replace a read-only file. The admin asked for it, so the mark goes, and
        // comes back should it fail all the same.
        let protected = fs::symlink_metadata(&to)
            .ok()
            .filter(|meta| meta.is_file() && meta.permissions().readonly());
        let Some(meta) = protected else {
            return Err(error);
        };
        let mut permissions = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows only: no mode is involved.
        permissions.set_readonly(false);
        fs::set_permissions(&to, permissions)?;
        fs::rename(&from, &to).inspect_err(|_| {
            let _ = fs::set_permissions(&to, meta.permissions());
        })
    }

    /// Fails when there is anything.
    pub fn place(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (wide(&self.path.join(from)), wide(&self.path.join(to)));
        // SAFETY: both are strings that end with a zero and outlive the call.
        let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
        match moved {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    pub fn link(&self, name: &str, target: &str, folder: bool) -> io::Result<()> {
        let path = self.path.join(name);
        match folder {
            true => symlink_dir(target, path),
            false => symlink_file(target, path),
        }
    }

    /// NTFS keeps names in its journal.
    pub fn sync(&self) {}

    /// Opens what `name` itself is to change its time and attributes.
    fn open_to_change(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    /// Time and attributes of this folder itself.
    pub fn finish(&self, entry: &Entry, _handover: Handover) -> io::Result<Lacking> {
        let folder = Self::open_to_change(&self.path)?;
        set_attributes(&folder, entry, 0)?;
        set_time(&folder, entry)?;
        Ok(Lacking::default())
    }

    /// Unlike on Unix nothing tells. The marker only brings back time and attributes here, which
    /// give nobody any rights.
    pub fn is_unfinished(&self) -> bool {
        true
    }

    /// Who owns it says little here: what counts are access lists.
    pub fn is_strange(&self) -> bool {
        false
    }

    /// Only the time of this folder.
    pub fn finish_time(&self, entry: &Entry) -> io::Result<()> {
        set_time(&Self::open_to_change(&self.path)?, entry)
    }

    pub fn finish_link(
        &self,
        name: &str,
        entry: &Entry,
        _handover: Handover,
    ) -> io::Result<Lacking> {
        set_time(&Self::open_to_change(&self.path.join(name))?, entry)?;
        Ok(Lacking::default())
    }

    /// Everything that can be set before the file has its name.
    pub fn finish_file(
        &self,
        file: &File,
        entry: &Entry,
        _handover: Handover,
    ) -> io::Result<Lacking> {
        set_time(file, entry)?;
        Ok(Lacking::default())
    }

    /// Only now: a read-only file could not be moved to its place on every file system.
    pub fn finish_placed(&self, file: &File, entry: &Entry) -> io::Result<()> {
        if entry.readonly || entry.hidden || entry.system {
            set_attributes(file, entry, FILE_ATTRIBUTE_ARCHIVE)?;
        }
        Ok(())
    }
}

/// The name something has in its folder, whichever of its names it was asked for by.
fn real_name(path: &Path) -> io::Result<String> {
    let path = wide(path);
    let mut found = WIN32_FIND_DATAW::default();
    // SAFETY: the path ends with a zero, and `found` is the structure the call fills. A name never
    // holds a wildcard, see `name_ok`.
    let search = unsafe { FindFirstFileW(path.as_ptr(), &raw mut found) };
    if search == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the search is open and not used any more.
    unsafe { FindClose(search) };
    let name = &found.cFileName;
    let end = name.iter().position(|unit| *unit == 0);
    Ok(String::from_utf16_lossy(&name[..end.unwrap_or(name.len())]))
}

/// Whether two names differ in case only.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase() || a.to_uppercase() == b.to_uppercase()
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn set_time(file: &File, entry: &Entry) -> io::Result<()> {
    let distance = Duration::from_nanos(entry.modified_ns.unsigned_abs());
    let time: Option<SystemTime> = match entry.modified_ns < 0 {
        true => UNIX_EPOCH.checked_sub(distance),
        false => UNIX_EPOCH.checked_add(distance),
    };
    let time = time.ok_or(io::ErrorKind::InvalidInput)?;
    file.set_times(FileTimes::new().set_modified(time))
}

fn set_attributes(file: &File, entry: &Entry, others: u32) -> io::Result<()> {
    let mut attributes = others;
    for (wanted, attribute) in [
        (entry.readonly, FILE_ATTRIBUTE_READONLY),
        (entry.hidden, FILE_ATTRIBUTE_HIDDEN),
        (entry.system, FILE_ATTRIBUTE_SYSTEM),
    ] {
        if wanted {
            attributes |= attribute;
        }
    }
    if attributes == 0 {
        attributes = FILE_ATTRIBUTE_NORMAL;
    }
    // Times of zero stay as they are.
    let info = FILE_BASIC_INFO {
        CreationTime: 0,
        LastAccessTime: 0,
        LastWriteTime: 0,
        ChangeTime: 0,
        FileAttributes: attributes,
    };
    // SAFETY: the handle is open for as long as `file` lives, and `info` is the structure that
    // `FileBasicInfo` names, given with its size.
    let set = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw const info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    };
    match set {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_folder_takes_nothing_from_the_one_above() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp");
        let root = root.join(format!("agent-private-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let dir = Dir::hold(root.canonicalize().unwrap()).unwrap();
        dir.make_private("private").unwrap();
        let private = dir.open("private").unwrap();
        private.make("inside").unwrap();
        drop(private.create("file").unwrap());
        let rules = |path: &str| {
            let shown = std::process::Command::new("icacls")
                .arg(root.join(path))
                .output()
                .unwrap();
            assert!(shown.status.success());
            let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
            (shown.matches(":(").count(), shown.matches("(I)").count())
        };
        assert_eq!(rules("private"), (3, 0));
        assert_eq!(rules("private/inside"), (3, 3));
        assert_eq!(rules("private/file"), (3, 3));
        drop((private, dir));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_are_the_same_in_another_case_only() {
        assert!(same_name("Ärger.TXT", "ärger.txt"));
        assert!(!same_name("longfilename.txt", "LONGFI~1.TXT"));
    }
}
