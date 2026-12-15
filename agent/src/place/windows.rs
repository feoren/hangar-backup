//! Open folders on Windows. Opened without sharing deletion, so nobody can move or delete a folder
//! while the restore is in it, and the whole paths below stay true.
//!
//! That leaves one way to lead a restore elsewhere: an empty folder can be turned into a junction
//! where it stands. So before anything in a folder is changed there is a guard in it, a file that
//! nobody can delete or move as long as it is open, and that says itself where it lies. With it the
//! folder is not empty and stays a folder. The guard goes when the agent closes it.

use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::io;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::{symlink_dir, symlink_file, MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Component, Path, PathBuf};
use std::ptr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hangar_backup_protocol::Entry;
use windows_sys::Win32::Foundation::{LocalFree, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FileBasicInfo, FileDispositionInfoEx, FindClose, FindFirstFileW,
    GetFinalPathNameByHandleW, MoveFileExW, SetFileInformationByHandle, FILE_ATTRIBUTE_ARCHIVE,
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM,
    FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_ON_CLOSE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
    VOLUME_NAME_DOS, WIN32_FIND_DATAW,
};

use super::{Found, Handover, Kind, Lacking, Unsafe, GUARD_END, GUARD_START};
use crate::paths;
use crate::read::modified_ns;

/// The name on the disk, which is one of its folder's own: a file also answers to other cases.
pub type Key = String;

/// Everything for the system, the administrators and whoever owns it, passed on to what is made
/// inside; nothing from the folder above.
const PRIVATE: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";

pub struct Dir {
    path: PathBuf,
    /// Where the system says it lies. `None` where it cannot tell, on some shares.
    real: Option<PathBuf>,
    /// Where paths start, such as a drive: no junction can take its place.
    top: bool,
    /// Before `_handle`, so it goes first.
    guard: RefCell<Option<File>>,
    /// Only held.
    _handle: File,
}

impl Dir {
    pub fn start(start: &str) -> io::Result<Self> {
        let mut dir = Self::hold(paths::to_system(start))?;
        dir.top = match &dir.real {
            // Some letters stand for a folder (`subst`), and that one can be exchanged.
            Some(real) if !start.starts_with('/') => real.parent().is_none(),
            Some(_) => true,
            None if start.starts_with('/') => true,
            // A drive that cannot tell where its folders lie could not be guarded.
            None => return Err(io::Error::other(Unsafe::Nowhere)),
        };
        Ok(dir)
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
            real: real_path(&handle).ok(),
            top: false,
            guard: RefCell::default(),
            _handle: handle,
        })
    }

    pub fn open(&self, name: &str) -> io::Result<Self> {
        let dir = Self::hold(self.path.join(name))?;
        self.check(dir.real.as_deref())?;
        Ok(dir)
    }

    /// Fails unless `real` lies directly in this folder.
    fn check(&self, real: Option<&Path>) -> io::Result<()> {
        let Some(own) = &self.real else {
            return Ok(());
        };
        match real.is_some_and(|real| lies_in(real, own)) {
            true => Ok(()),
            false => Err(io::Error::other(Unsafe::Exchanged)),
        }
    }

    /// Before every change in this folder: from now on it stays what it is.
    fn guard(&self) -> io::Result<()> {
        let mut guard = self.guard.borrow_mut();
        if self.top || guard.is_some() {
            return Ok(());
        }
        // Nobody can know the name before, and take it.
        let random = RandomState::new().build_hasher().finish();
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            // Without deleting, which renaming is too.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(
                self.path
                    .join(format!("{GUARD_START}{random:016x}{GUARD_END}")),
            )?;
        // When it lies elsewhere it goes again right here.
        self.check(real_path(&file).ok().as_deref())?;
        *guard = Some(file);
        Ok(())
    }

    /// Takes the guard away, so that nothing changes the time of the folder later.
    fn release(&self) {
        let Some(guard) = self.guard.take() else {
            return;
        };
        // Its name goes with this handle, also while another program, such as a virus scanner, still
        // reads it. Windows wants to hear first that the file is no longer one that goes by itself.
        // Where the file system cannot do that it goes with the last one that holds it.
        let gone = dispose(&guard, FILE_DISPOSITION_FLAG_ON_CLOSE).and_then(|()| {
            let now = FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS;
            dispose(&guard, now)
        });
        if gone.is_err() {
            let by_itself = FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_ON_CLOSE;
            let _ = dispose(&guard, by_itself)
                .or_else(|_| dispose(&guard, FILE_DISPOSITION_FLAG_DELETE));
        }
    }

    pub fn make(&self, name: &str) -> io::Result<()> {
        self.guard()?;
        fs::create_dir(self.path.join(name))
    }

    /// A folder only the agent's user and the administrators may enter. Below `C:/` Windows would
    /// let every user of the computer change what is in a new folder. On a share the other computer
    /// says who may do what.
    pub fn make_private(&self, name: &str) -> io::Result<()> {
        self.guard()?;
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
        self.guard()?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join(name))
    }

    /// A file or link, never a folder.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        let path = self.path.join(name);
        // Mostly there is nothing, and the folder keeps its time.
        fs::symlink_metadata(&path)?;
        self.guard()?;
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() && meta.file_attributes() & 0x10 != 0 {
            return fs::remove_dir(path);
        }
        fs::remove_file(path)
    }

    /// Takes the place of a file or link in one step.
    pub fn replace(&self, from: &str, to: &str) -> io::Result<()> {
        self.guard()?;
        let (from, to) = (self.path.join(from), self.path.join(to));
        let Err(error) = fs::rename(&from, &to) else {
            return Ok(());
        };
        // Windows does not replace a read-only file. The admin asked for it, so the mark goes, and
        // comes back should it fail all the same.
        // By its handle, which is the file itself and never what a link names.
        let Ok(file) = Self::open_to_change(&to) else {
            return Err(error);
        };
        let meta = file.metadata()?;
        if !meta.is_file() || !meta.permissions().readonly() {
            return Err(error);
        }
        let mut permissions = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows only: no mode is involved.
        permissions.set_readonly(false);
        file.set_permissions(permissions)?;
        // A share replaces no file that is open.
        drop(file);
        fs::rename(&from, &to).inspect_err(|_| {
            if let Ok(file) = Self::open_to_change(&to) {
                let _ = file.set_permissions(meta.permissions());
            }
        })
    }

    /// Fails when there is anything.
    pub fn place(&self, from: &str, to: &str) -> io::Result<()> {
        self.guard()?;
        let (from, to) = (wide(&self.path.join(from)), wide(&self.path.join(to)));
        // SAFETY: both are strings that end with a zero and outlive the call.
        let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
        match moved {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    pub fn link(&self, name: &str, target: &str, folder: bool) -> io::Result<()> {
        self.guard()?;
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

    /// Time and attributes of this folder itself, as the last thing: the guard goes before, because
    /// that changes the time too.
    pub fn finish(&self, entry: &Entry, _handover: Handover) -> io::Result<Lacking> {
        self.release();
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
        self.release();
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

/// Says how an open file is to be deleted.
fn dispose(file: &File, flags: u32) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO_EX { Flags: flags };
    // SAFETY: the handle is open for as long as `file` lives, and `info` is the structure that
    // `FileDispositionInfoEx` names, given with its size.
    let set = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    match set {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Whether `path` is one name below `folder`. The start of a share has no slash at its end, the
/// paths below it have one there, and to the standard library these are different.
fn lies_in(path: &Path, folder: &Path) -> bool {
    let mut rest = match path.strip_prefix(folder) {
        Ok(rest) => rest.components(),
        Err(_) => return false,
    }
    .filter(|part| *part != Component::RootDir);
    matches!(
        (rest.next(), rest.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Where an open file or folder lies, without any link on the way.
fn real_path(file: &File) -> io::Result<PathBuf> {
    let mut path = vec![0_u16; 512];
    loop {
        let room = u32::try_from(path.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: the handle is open for as long as `file` lives, and the call writes at most
        // `room` units into `path`.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                room,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < path.len() {
            path.truncate(length);
            return Ok(OsString::from_wide(&path).into());
        }
        path.resize(length + 1, 0);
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

    /// Turns an empty folder into a junction without moving or deleting it.
    fn make_junction(folder: &Path, target: &Path) -> io::Result<()> {
        use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
        use windows_sys::Win32::System::IO::DeviceIoControl;
        const MOUNT_POINT: u32 = 0xA000_0003;
        let plain = target.to_str().unwrap().trim_start_matches(r"\\?\");
        let target: Vec<u16> = format!(r"\??\{plain}").encode_utf16().collect();
        let length = u16::try_from(target.len() * 2).unwrap();
        // Tag, length of what follows the first 8 bytes, reserved, then offset and length of the
        // target and of a name to show, which is empty, each with a zero at its end.
        let mut data = MOUNT_POINT.to_le_bytes().to_vec();
        for number in [length + 12, 0, 0, length, length + 2, 0] {
            data.extend(number.to_le_bytes());
        }
        data.extend(target.iter().flat_map(|unit| unit.to_le_bytes()));
        data.extend([0; 4]);
        let handle = Dir::open_to_change(folder)?;
        let mut returned = 0;
        // SAFETY: the handle is open, `data` is given with its length, and nothing is returned but
        // the count.
        let set = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                data.as_ptr().cast(),
                u32::try_from(data.len()).unwrap(),
                ptr::null_mut(),
                0,
                &raw mut returned,
                ptr::null_mut(),
            )
        };
        match set {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    /// A fresh folder with these folders in it.
    fn folders(test: &str, names: &[&str]) -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp");
        let root = root.join(format!("agent-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for name in names {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        root.canonicalize().unwrap()
    }

    /// What lies in a folder, as names.
    fn names_in(folder: &Path) -> Vec<String> {
        let files = fs::read_dir(folder).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        names.collect()
    }

    #[test]
    fn nothing_is_changed_behind_a_junction() {
        let root = folders("junction", &["target", "elsewhere/inside"]);
        fs::write(root.join("elsewhere/kept"), b"x").unwrap();
        let top = Dir::hold(root.clone()).unwrap();
        let target = top.open("TARGET").unwrap();
        make_junction(&root.join("target"), &root.join("elsewhere")).unwrap();
        let kind = fs::symlink_metadata(root.join("target")).unwrap();
        assert!(kind.file_type().is_symlink(), "the attack itself works");
        assert!(target.open("inside").is_err());
        assert!(target.create("new").is_err());
        assert!(target.make("new").is_err());
        assert!(target.make_private("new").is_err());
        assert!(target.link("new", "x", false).is_err());
        assert!(target.remove("kept").is_err());
        assert!(target.replace("kept", "new").is_err());
        assert!(target.place("kept", "new").is_err());
        assert!(top.open("target").is_err());
        let mut left = names_in(&root.join("elsewhere"));
        left.sort();
        assert_eq!(left, ["inside", "kept"]);
        drop((target, top));
        fs::remove_dir(root.join("target")).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_folder_in_use_stays_where_it_is_whatever_is_deleted_in_it() {
        let root = folders("guard", &["target", "elsewhere"]);
        let path = root.join("target");
        let top = Dir::hold(root.clone()).unwrap();
        let target = top.open("target").unwrap();
        assert!(target.remove("nothing").is_err());
        assert!(names_in(&path).is_empty(), "looking changes nothing");
        let file = target.create("file").unwrap();
        fs::remove_file(path.join("file")).unwrap();
        let [guard] = names_in(&path).try_into().unwrap();
        assert!(super::super::is_guard(&guard));
        assert!(fs::remove_file(path.join(&guard)).is_err());
        assert!(fs::rename(path.join(&guard), root.join("away")).is_err());
        assert!(make_junction(&path, &root.join("elsewhere")).is_err());
        drop(file);
        drop(target.create("file").unwrap());
        target.replace("file", "done").unwrap();
        drop(target);
        assert_eq!(names_in(&path), ["done"]);
        drop(top);
        fs::remove_dir_all(&root).unwrap();
    }

    /// A virus scanner that reads the guard must not change the time of the folder afterwards.
    #[test]
    fn the_guard_goes_also_while_somebody_reads_it() {
        let root = folders("guard-read", &["target"]);
        let path = root.join("target");
        let target = Dir::hold(path.clone()).unwrap();
        drop(target.create("file").unwrap());
        let mut names = names_in(&path);
        names.retain(|name| super::super::is_guard(name));
        let reader = fs::File::open(path.join(&names[0])).unwrap();
        target.release();
        assert_eq!(names_in(&path), ["file"]);
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(reader);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
        drop(target);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_admin_learns_that_a_folder_was_exchanged() {
        let error = io::Error::other(Unsafe::Exchanged);
        assert_eq!(super::super::reason(&error), Unsafe::Exchanged.to_string());
    }

    #[test]
    fn only_what_is_directly_in_a_folder_lies_in_it() {
        for (path, folder, inside) in [
            (r"\\?\C:\a", r"\\?\C:\", true),
            (r"\\?\C:\a\b", r"\\?\C:\a", true),
            (r"\\?\C:\a\b", r"\\?\C:\", false),
            (r"\\?\C:\ab", r"\\?\C:\a", false),
            (r"\\?\C:\a", r"\\?\C:\a", false),
            (r"\\?\UNC\nas\share\a", r"\\?\UNC\nas\share", true),
            (r"\\?\UNC\nas\share\a\b", r"\\?\UNC\nas\share", false),
            (r"\\?\UNC\nas\other\a", r"\\?\UNC\nas\share", false),
            (r"\\?\UNC\nas\share\", r"\\?\UNC\nas\share", false),
        ] {
            assert_eq!(lies_in(path.as_ref(), folder.as_ref()), inside, "{path}");
        }
    }

    #[test]
    fn names_are_the_same_in_another_case_only() {
        assert!(same_name("Ärger.TXT", "ärger.txt"));
        assert!(!same_name("longfilename.txt", "LONGFI~1.TXT"));
    }
}
