//! Open folders on Windows. Opened without sharing deletion, so nobody can move or delete a folder
//! while the restore is in it, and the whole paths below stay true.
//!
//! That leaves one way to lead a restore elsewhere: an empty folder can be turned into a junction
//! where it stands. So before anything in a folder is changed there is a guard in it, a file that
//! nobody can delete or move as long as it is open, and that says itself where it lies. With it the
//! folder is not empty and stays a folder. The guard goes when the agent closes it.

use std::cell::RefCell;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::{symlink_dir, symlink_file, MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hangar_backup_protocol::Entry;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    FileBasicInfo, FileDispositionInfoEx, FindClose, FindFirstFileW, MoveFileExW,
    SetFileInformationByHandle, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM, FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_ON_CLOSE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, READ_CONTROL, WIN32_FIND_DATAW,
};

use super::own::id_of;
use super::{Budget, Found, Handover, Kind, Lacking, Unsafe, GUARD_END, GUARD_START};
use crate::paths;
use crate::read::modified_ns;
use crate::real::{self, bounded_in, lies_in, real_path, BUDGET, PATIENCE};

/// As [`Dir::is_exposed`] for the folder at `path`, which is looked at itself and never through a
/// link.
fn exposed(path: &Path) -> bool {
    real::open_to_all_at(path).is_ok_and(|open| open)
}

/// The owner can always change the rules, so an owner of the others counts too.
fn is_open(exposure: real::Exposure) -> bool {
    exposure.owner_is_other || exposure.others_change
}

/// The name on the disk, which is one of its folder's own: a file also answers to other cases.
pub type Key = String;

/// Everything for the system, the administrators and whoever owns it, passed on to what is made
/// inside; nothing from the folder above.
const PRIVATE: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";

/// How the system writes a path on another computer.
const SHARE_START: &str = r"\\?\UNC\";

/// Gives a file that was written beside its place its name, see [`Dir::placer`].
pub struct Placer {
    from: PathBuf,
    to: PathBuf,
    /// As the folder has them, see [`Dir`].
    patience: Duration,
    budget: Duration,
    spent: Arc<AtomicU64>,
}

impl Placer {
    /// Fails when there is anything.
    pub fn place(&self) -> io::Result<()> {
        #[cfg(feature = "test-hooks")]
        crate::testing::before_place(&self.to.file_name().unwrap_or_default().to_string_lossy())?;
        self.wait(|| rename_new(&self.from, &self.to))
    }

    /// Removes what was written and gets no name.
    pub fn discard(&self) {
        let _ = self.wait(|| fs::remove_file(&self.from));
    }

    /// As [`Dir::wait`]: whoever may read the folder can hold the file with an oplock.
    fn wait<T>(&self, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        bounded_in(self.patience, self.budget, &self.spent, work)
    }
}

fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are strings that end with a zero and outlive the call.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
    match moved {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Gives a file another name in the same folder. Fails when there is anything.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let (Some(from), Some(name)) = (from.file_name(), to.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    // A name alone lies in the folder the program was started in.
    let folder = to.parent().filter(|folder| !folder.as_os_str().is_empty());
    // In the form that knows no limit of 260 characters.
    let folder = fs::canonicalize(folder.unwrap_or(".".as_ref()))?;
    rename_new(&folder.join(from), &folder.join(name))
}

pub struct Dir {
    path: PathBuf,
    /// Where the system says it lies. `None` where it cannot tell, on some shares.
    real: Option<PathBuf>,
    /// Where paths start, such as a drive: no junction can take its place.
    top: bool,
    /// How long a change may wait for a program that keeps a file back with an oplock.
    patience: Duration,
    /// How long all such waits of one restore may take together, and what they took so far.
    budget: Duration,
    spent: Budget,
    /// Before `handle`, so it goes first.
    guard: RefCell<Option<File>>,
    /// Held, and asked who may change the folder.
    handle: File,
}

impl Dir {
    pub fn start(start: &str, budget: &Budget) -> io::Result<Self> {
        let mut dir = Self::hold_in(paths::to_system(start), budget.clone())?;
        // It may begin inside: a letter for a folder, or a share.
        dir.allowed()?;
        dir.top = match &dir.real {
            // Some letters stand for a folder (`subst`), and that one can be exchanged.
            Some(real) if !start.starts_with('/') => real.parent().is_none(),
            Some(_) => true,
            None if start.starts_with('/') => true,
            // A drive that cannot tell where its folders lie could not be guarded.
            None => return Err(io::Error::other(Unsafe::Nowhere)),
        };
        if dir.spent.no_links {
            dir.is_whole_drive().map_err(io::Error::other)?;
        }
        Ok(dir)
    }

    /// Nothing above the start may be a link either, and nobody can look above a letter for a folder.
    /// On a share the other computer follows links by itself.
    fn is_whole_drive(&self) -> Result<(), Unsafe> {
        let of_share = |path: &Path| path.as_os_str().to_string_lossy().starts_with(SHARE_START);
        match &self.real {
            _ if of_share(&self.path) => Err(Unsafe::Network),
            Some(real) if of_share(real) => Err(Unsafe::Network),
            Some(real) if real.parent().is_some() => Err(Unsafe::Letter),
            Some(_) => Ok(()),
            None => Err(Unsafe::Nowhere),
        }
    }

    /// Fails for a link, also for a junction.
    #[cfg(test)]
    fn hold(path: PathBuf) -> io::Result<Self> {
        Self::hold_in(path, Budget::default())
    }

    fn hold_in(path: PathBuf, budget: Budget) -> io::Result<Self> {
        let handle = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        let meta = handle.metadata()?;
        let leads_on = budget.no_links && is_reparse_point(&meta);
        if !meta.is_dir() || meta.file_type().is_symlink() || leads_on {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self {
            path,
            real: real_path(&handle).ok(),
            top: false,
            patience: PATIENCE,
            budget: BUDGET,
            spent: budget,
            guard: RefCell::default(),
            handle,
        })
    }

    pub fn open(&self, name: &str) -> io::Result<Self> {
        self.spare(name)?;
        let dir = Self::hold_in(self.path.join(name), self.spent.clone())?;
        self.check(dir.real.as_deref())?;
        dir.allowed()?;
        Ok(dir)
    }

    /// Fails for one of the agent's own folders.
    fn allowed(&self) -> io::Result<()> {
        let own = &self.spent.own;
        let kept = !own.is_empty()
            && (own.is_folder(id_of(&self.handle)) || own.holds(self.real.as_deref()));
        match kept {
            true => Err(io::Error::other(Unsafe::Own)),
            false => Ok(()),
        }
    }

    /// Fails for a name the agent keeps for itself here.
    pub fn spare(&self, name: &str) -> io::Result<()> {
        let own = &self.spent.own;
        match !own.is_empty() && own.is_name(id_of(&self.handle), name) {
            true => Err(io::Error::other(Unsafe::Own)),
            false => Ok(()),
        }
    }

    /// Fails unless `real` lies directly in this folder.
    fn check(&self, real: Option<&Path>) -> io::Result<()> {
        let Some(own) = &self.real else {
            return match self.spent.no_links {
                true => Err(io::Error::other(Unsafe::Nowhere)),
                false => Ok(()),
            };
        };
        match real.is_some_and(|real| lies_in(real, own)) {
            true => Ok(()),
            false => Err(io::Error::other(Unsafe::Exchanged)),
        }
    }

    /// A call that may wait for a program that keeps a file back with an oplock, within the budget of
    /// the whole restore.
    fn wait<T>(&self, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        bounded_in(self.patience, self.budget, &self.spent.spent, work)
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
        self.spare(name)?;
        self.guard()?;
        fs::create_dir(self.path.join(name))
    }

    /// A folder only the agent's user and the administrators may enter. Below `C:/` Windows would
    /// let every user of the computer change what is in a new folder. On a share the other computer
    /// says who may do what.
    pub fn make_private(&self, name: &str) -> io::Result<()> {
        self.spare(name)?;
        self.guard()?;
        let path = self.path.join(name);
        if path.as_os_str().to_string_lossy().starts_with(r"\\?\UNC\") {
            return fs::create_dir(path);
        }
        real::make_folder(&path, PRIVATE)
    }

    pub fn look(&self, name: &str) -> io::Result<Option<Found>> {
        if !self.spent.no_links {
            return self.look_by_path(name);
        }
        match self.look_here(name) {
            Ok(None) => Ok(None),
            Ok(Some((found, real))) if self.check(Some(&real)).is_ok() => Ok(Some(found)),
            // It lies elsewhere, or cannot be asked. Which of the two is said only once this folder
            // cannot be exchanged any more: the difference would tell what is there.
            Ok(Some(_)) | Err(_) => {
                self.guard()?;
                let Some((found, real)) = self.look_here(name)? else {
                    return Ok(None);
                };
                self.check(Some(&real))?;
                Ok(Some(found))
            }
        }
    }

    /// Everything from one handle, with where that lies: this folder could be exchanged for a junction
    /// while nothing is in it, and what is seen behind one is nobody's business.
    fn look_here(&self, name: &str) -> io::Result<Option<(Found, PathBuf)>> {
        let open = |access| {
            OpenOptions::new()
                .access_mode(access)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))
        };
        let file = match open(FILE_READ_ATTRIBUTES | READ_CONTROL) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                open(FILE_READ_ATTRIBUTES)
            }
            opened => opened,
        };
        let file = match file {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let meta = file.metadata()?;
        let real = real_path(&file)?;
        let own = real.file_name().ok_or(io::ErrorKind::InvalidData)?;
        let own = own.to_string_lossy().into_owned();
        let kind = kind_of(&meta, true);
        let exposed = kind == Kind::Folder && real::open_to_all(&file).is_ok_and(|open| open);
        Ok(Some((found(&meta, kind, own, name, exposed), real)))
    }

    fn look_by_path(&self, name: &str) -> io::Result<Option<Found>> {
        let path = self.path.join(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let kind = kind_of(&meta, false);
        let own = real_name(&path)?;
        let exposed = kind == Kind::Folder && exposed(&path);
        Ok(Some(found(&meta, kind, own, name, exposed)))
    }

    /// Whose link it is takes more than the standard library, so none is followed. Whoever wants
    /// to restore there names the real folder.
    pub fn trusted_link(&self, _name: &str) -> io::Result<Option<String>> {
        Ok(None)
    }

    pub fn create(&self, name: &str) -> io::Result<File> {
        self.spare(name)?;
        self.guard()?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.path.join(name))
    }

    /// A new file that only the system, the administrators and the agent's user may open, which is
    /// set before anything is written to it. Below `C:/` Windows hands every user of the computer
    /// what is made in a folder.
    pub fn create_private(&self, name: &str) -> io::Result<File> {
        self.spare(name)?;
        self.guard()?;
        let path = self.path.join(name);
        if path.as_os_str().to_string_lossy().starts_with(r"\\?\UNC\") {
            // The other computer says who may do what there.
            return self.create(name);
        }
        // With the rules from the first moment: no program can open it before they are set.
        real::create_file(&path, PRIVATE)
    }

    /// A file that is there, for reading. Fails for a link.
    pub fn open_file(&self, name: &str) -> io::Result<File> {
        let file = self.wait(|| {
            OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))
        })?;
        let meta = file.metadata()?;
        if !meta.is_file() || is_reparse_point(&meta) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(file)
    }

    /// Waits, within the patience, until no program holds `name` back with an oplock: an open that
    /// shares nothing has to wait for one of any kind, one for reading only for some. Fails only
    /// when that wait was in vain. Where a program merely has the file open the open fails at once,
    /// which says nothing of whether the file can be replaced.
    fn await_free(&self, name: &str) -> io::Result<()> {
        // What was waited in vain is added to the account, and nothing else is. On one of its own
        // first: other threads add to the shared one meanwhile.
        let shared = &self.spent.spent;
        let before = shared.load(Ordering::Relaxed);
        let own = AtomicU64::new(before);
        let opened = bounded_in(self.patience, self.budget, &own, || {
            OpenOptions::new()
                .read(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))
        });
        let in_vain = own.into_inner().saturating_sub(before);
        shared.fetch_add(in_vain, Ordering::Relaxed);
        match opened {
            Err(error) if in_vain > 0 => Err(error),
            _ => Ok(()),
        }
    }

    /// Takes the place of `to` as [`Dir::replace`] does, but waits for what holds it first and
    /// asks `still` in between.
    pub fn replace_once_free<E: From<io::Error>>(
        &self,
        from: &str,
        to: &str,
        still: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        let free = self.await_free(to);
        still()?;
        // Waiting again in `replace` would cost the budget twice.
        free?;
        Ok(self.replace(from, to)?)
    }

    /// A file or link, never a folder.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        self.spare(name)?;
        let path = self.path.join(name);
        // Mostly there is nothing, and the folder keeps its time.
        fs::symlink_metadata(&path)?;
        self.guard()?;
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() && meta.file_attributes() & 0x10 != 0 {
            return fs::remove_dir(path);
        }
        self.wait(|| fs::remove_file(&path))
    }

    /// Takes the place of a file or link in one step.
    pub fn replace(&self, from: &str, to: &str) -> io::Result<()> {
        self.spare(to)?;
        self.guard()?;
        let (from, to) = (self.path.join(from), self.path.join(to));
        let Err(error) = self.wait(|| fs::rename(&from, &to)) else {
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
        // The mark belongs to the file and not to the name: with another name, which may be that of
        // somebody else, it would go from that one too.
        if real::names_of(&file)? > 1 {
            return Err(error);
        }
        let mut permissions = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows only: no mode is involved.
        permissions.set_readonly(false);
        file.set_permissions(permissions)?;
        // A share replaces no file that is open.
        drop(file);
        self.wait(|| fs::rename(&from, &to)).inspect_err(|_| {
            if let Ok(file) = Self::open_to_change(&to) {
                let _ = file.set_permissions(meta.permissions());
            }
        })
    }

    /// Fails when there is anything.
    pub fn place(&self, from: &str, to: &str) -> io::Result<()> {
        self.placer(from, to)?.place()
    }

    /// [`Dir::place`] for another thread to do later. The folder stays what it is as long as this
    /// `Dir` lives, so that has to be longer.
    pub fn placer(&self, from: &str, to: &str) -> io::Result<Placer> {
        self.spare(to)?;
        self.guard()?;
        Ok(Placer {
            from: self.path.join(from),
            to: self.path.join(to),
            patience: self.patience,
            budget: self.budget,
            spent: self.spent.spent.clone(),
        })
    }

    /// Where the link under `name` leads, as Windows tells it; the form may differ from the one
    /// the link was made with, which only ever makes a copy more likely.
    pub fn link_target(&self, name: &str) -> io::Result<Option<String>> {
        self.guard()?;
        let target = fs::read_link(self.path.join(name))?;
        Ok(target.to_str().map(str::to_owned))
    }

    pub fn link(&self, name: &str, target: &str, folder: bool) -> io::Result<()> {
        self.spare(name)?;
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
    pub fn finish(&self, entry: &Entry, _handover: Handover, _made: bool) -> io::Result<Lacking> {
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

    /// Nothing that a restore gives a folder here lets anybody in.
    pub fn is_fresh(&self) -> bool {
        true
    }

    /// Whether what is put here is there for whoever signs in, see [`real::open_to_all`].
    pub fn is_exposed(&self) -> bool {
        real::open_to_all(&self.handle).is_ok_and(|open| open)
    }

    /// Whether others than the system, the administrators and the agent's user may change it.
    /// What cannot be asked of it is not held against it.
    pub fn is_strange(&self) -> bool {
        real::exposure(&self.handle, true).is_ok_and(is_open)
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
        let link = Self::open_to_change(&self.path.join(name))?;
        // Something else may have been put under the name meanwhile.
        if !link.metadata()?.file_type().is_symlink() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        set_time(&link, entry)?;
        Ok(Lacking::default())
    }

    /// Everything that can be set before the file has its name.
    pub fn finish_file(
        &self,
        file: &File,
        entry: &Entry,
        _handover: Handover,
    ) -> io::Result<Lacking> {
        finish_file(file, entry, _handover)
    }

    /// Only now: a read-only file could not be moved to its place on every file system.
    pub fn finish_placed(&self, file: &File, entry: &Entry) -> io::Result<()> {
        finish_placed(file, entry)
    }
}

/// [`Dir::finish_file`], which needs nothing of the folder.
pub fn finish_file(file: &File, entry: &Entry, _handover: Handover) -> io::Result<Lacking> {
    set_time(file, entry)?;
    Ok(Lacking::default())
}

/// [`Dir::finish_placed`], likewise.
pub fn finish_placed(file: &File, entry: &Entry) -> io::Result<()> {
    if entry.readonly || entry.hidden || entry.system {
        set_attributes(file, entry, FILE_ATTRIBUTE_ARCHIVE)?;
    }
    Ok(())
}

fn kind_of(meta: &fs::Metadata, no_links: bool) -> Kind {
    // Some program behind another kind of reparse point decides what a folder shows. A file is only
    // ever replaced as a whole, so there it does not matter.
    let leads_on = no_links && meta.is_dir() && is_reparse_point(meta);
    if meta.file_type().is_symlink() || leads_on {
        Kind::Link
    } else if meta.is_dir() {
        Kind::Folder
    } else if meta.is_file() {
        Kind::File
    } else {
        Kind::Other
    }
}

/// `own` is the name on the disk of what was asked for as `name`.
fn found(meta: &fs::Metadata, kind: Kind, own: String, name: &str, exposed: bool) -> Found {
    Found {
        kind,
        short: !same_name(&own, name),
        key: own,
        linked: false,
        modified_ns: modified_ns(meta),
        size: meta.len(),
        // Who owns it says little here: what counts are access lists.
        stranger: None,
        exposed,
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

/// Links and junctions, and whatever else a program put in the way of the file system.
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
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
    use std::ptr;

    use super::*;

    fn read_only(path: &Path, on: bool) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)] // Windows only: no mode is involved.
        permissions.set_readonly(on);
        fs::set_permissions(path, permissions).unwrap();
    }

    /// A folder of another account is what a restore as the system finds in every profile. Only one
    /// that everybody who signs in may open makes restored files readable that nobody meant to be.
    #[test]
    fn only_a_folder_open_to_whoever_signs_in_is_worth_a_warning() {
        const OWN: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)";
        let temp = crate::testutil::TempDir::new("place-exposed");
        let cases = [
            ("own", "", false),
            (
                "another-account",
                "(A;OICI;FA;;;S-1-5-21-1-2-3-1001)",
                false,
            ),
            ("everybody-reads", "(A;OICI;FR;;;WD)", true),
            ("users-read-files", "(A;OIIO;FR;;;BU)", true),
            ("signed-in-change", "(A;OICI;0x1301bf;;;AU)", true),
        ];
        for (name, more, warned) in cases {
            let folder = temp.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::create_dir(folder.join("inside")).unwrap();
            real::set_rules(&folder.join("inside"), &format!("{OWN}{more}")).unwrap();
            let budget = Budget::default();
            let path = paths::to_protocol(&folder.join("inside")).unwrap();
            let found = crate::place::resolve(&path, false, &budget).unwrap();
            assert_eq!(found.exposed, warned, "{name}: the chosen folder");
            let dir = Dir::hold(folder.clone()).unwrap();
            let found = dir.look("inside").unwrap().unwrap();
            assert_eq!(found.exposed, warned, "{name}: a folder within");
        }
    }

    /// A hard link in the target to a read-only file of somebody else: replacing it must not take
    /// the mark off that file, which all its names share.
    /// Waiting for a held file is paid once: otherwise a few of them use up the budget, and one
    /// that is let go of in a moment is no longer waited for.
    #[test]
    fn a_held_file_costs_the_budget_one_wait_only() {
        use crate::testutil::{oplock::Holder, TempDir};
        let temp = TempDir::new("place-once");
        let path = |name: &str| temp.path().join(name);
        for name in ["held1", "held2", "soon"] {
            fs::write(path(name), "theirs").unwrap();
        }
        fs::write(path("new"), "restored").unwrap();
        let mut dir = Dir::hold(temp.path().to_owned()).unwrap();
        (dir.patience, dir.budget) = (Duration::from_secs(2), Duration::from_secs(6));
        let holders = [Holder::new(&path("held1")), Holder::new(&path("held2"))];
        let go = || Ok::<(), io::Error>(());
        for name in ["held1", "held2"] {
            let failed = dir.replace_once_free("new", name, go).unwrap_err();
            assert_eq!(failed.raw_os_error(), Some(32), "{failed:?}");
        }
        let soon = path("soon");
        let (ready, waiting) = std::sync::mpsc::channel();
        let other = std::thread::spawn(move || {
            let holder = Holder::new(&soon);
            ready.send(()).unwrap();
            assert!(holder.is_asked(10_000));
            std::thread::sleep(Duration::from_millis(800));
            holder.release();
        });
        waiting.recv().unwrap();
        dir.replace_once_free("new", "soon", go).unwrap();
        other.join().unwrap();
        drop(holders);
        assert_eq!(fs::read_to_string(path("soon")).unwrap(), "restored");
        assert_eq!(fs::read_to_string(path("held1")).unwrap(), "theirs");
    }

    #[test]
    fn a_file_that_a_program_merely_has_open_is_replaced_all_the_same() {
        let temp = crate::testutil::TempDir::new("windows-await-free");
        let folder = paths::to_protocol(temp.path()).unwrap();
        let dir = crate::place::resolve(&folder, false, &Budget::default())
            .unwrap()
            .dir;
        std::fs::write(temp.path().join("new"), "new").unwrap();
        std::fs::write(temp.path().join("old"), "old").unwrap();
        // It shares everything, as scanners and indexers do.
        let open = File::open(temp.path().join("old")).unwrap();
        let begun = std::time::Instant::now();
        dir.await_free("old").unwrap();
        assert!(
            begun.elapsed() < Duration::from_secs(1),
            "{:?}",
            begun.elapsed()
        );
        dir.replace("new", "old").unwrap();
        drop(open);
        assert_eq!(std::fs::read(temp.path().join("old")).unwrap(), b"new");
    }

    #[test]
    fn replacing_a_name_of_a_shared_file_leaves_the_other_names_alone() {
        let temp = crate::testutil::TempDir::new("place-hard-link");
        let [victim, name, new] = ["victim", "name", "new"].map(|name| temp.path().join(name));
        fs::write(&victim, "theirs").unwrap();
        read_only(&victim, true);
        fs::hard_link(&victim, &name).unwrap();
        fs::write(&new, "restored").unwrap();
        let dir = Dir::hold(temp.path().to_owned()).unwrap();
        dir.replace("new", "name").unwrap_err();
        assert!(fs::metadata(&victim).unwrap().permissions().readonly());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "theirs");
        assert_eq!(fs::read_to_string(&name).unwrap(), "theirs");
        // Without the other name it is replaced, as before.
        fs::remove_file(&victim).ok();
        read_only(&name, true);
        dir.replace("new", "name").unwrap();
        assert_eq!(fs::read_to_string(&name).unwrap(), "restored");
        drop(dir);
    }

    /// Whoever may read the folder can hold the file that is being written with an oplock, so giving
    /// it its name and removing it must not wait for them for ever either.
    #[test]
    fn a_temporary_file_that_another_program_holds_is_given_up_after_a_while() {
        use crate::testutil::{oplock::Holder, TempDir};
        let temp = TempDir::new("place-oplock-placer");
        let new = temp.path().join("new");
        fs::write(&new, "restored").unwrap();
        let mut dir = Dir::hold(temp.path().to_owned()).unwrap();
        dir.patience = Duration::from_millis(500);
        let placer = dir.placer("new", "name").unwrap();
        let holder = Holder::of_a_reader(&new);
        let begun = std::time::Instant::now();
        let failed = placer.place().unwrap_err();
        assert_eq!(failed.raw_os_error(), Some(32), "{failed:?}");
        placer.discard();
        assert!(holder.is_asked(0));
        assert!(
            begun.elapsed() < Duration::from_secs(8),
            "{:?}",
            begun.elapsed()
        );
        holder.release();
        assert!(!temp.path().join("name").exists());
    }

    /// Somebody who holds a file at the target with an oplock and never answers must not hold up the
    /// restore: the change is given up, with the error of a file in use, and the file stays as it was.
    #[test]
    fn a_name_that_another_program_holds_back_is_given_up_after_a_while() {
        use crate::testutil::{oplock::Holder, TempDir};
        let temp = TempDir::new("place-oplock");
        let (held, new) = (temp.path().join("held"), temp.path().join("new"));
        fs::write(&held, "theirs").unwrap();
        fs::write(&new, "restored").unwrap();
        let mut dir = Dir::hold(temp.path().to_owned()).unwrap();
        dir.patience = Duration::from_millis(500);
        let holder = Holder::new(&held);
        for failed in [
            dir.replace("new", "held").unwrap_err(),
            dir.remove("held").unwrap_err(),
        ] {
            assert_eq!(failed.raw_os_error(), Some(32), "{failed:?}");
        }
        assert!(holder.is_asked(0));
        // The same for a file that is only read, as the image of a disk does.
        let failed = dir.open_file("held").unwrap_err();
        assert_eq!(failed.raw_os_error(), Some(32), "{failed:?}");
        assert_eq!(fs::read_to_string(&new).unwrap(), "restored");
        holder.release();
        assert_eq!(fs::read_to_string(&held).unwrap(), "theirs");
        dir.replace("new", "held").unwrap();
        assert_eq!(fs::read_to_string(&held).unwrap(), "restored");
    }

    /// One cut-off wait per file is not enough for a restore either: of many target files that nobody
    /// gives up, the restore as a whole may wait for the budget and no longer. The folders of one
    /// restore spend from one account.
    #[test]
    fn many_target_files_nobody_gives_up_do_not_hold_the_restore_up_for_long() {
        use crate::testutil::{oplock::Holder, TempDir};
        let temp = TempDir::new("place-oplock-many");
        let (patience, budget) = (Duration::from_secs(2), Duration::from_secs(2));
        fs::create_dir(temp.path().join("below")).unwrap();
        let mut top = Dir::hold(temp.path().to_owned()).unwrap();
        (top.patience, top.budget) = (patience, budget);
        let mut below = top.open("below").unwrap();
        (below.patience, below.budget) = (patience, budget);
        let mut holders = Vec::new();
        let mut targets = Vec::new();
        for (folder, dir) in [("", &top), ("below", &below)] {
            fs::write(temp.path().join(folder).join("new"), "restored").unwrap();
            for number in 0..6 {
                let name = format!("held{number}");
                let held = temp.path().join(folder).join(&name);
                fs::write(&held, "theirs").unwrap();
                holders.push(Holder::new(&held));
                targets.push((dir, name));
            }
        }
        let begun = std::time::Instant::now();
        for (dir, name) in targets {
            let failed = dir.replace("new", &name).unwrap_err();
            assert_eq!(failed.raw_os_error(), Some(32), "{failed:?}");
        }
        let took = begun.elapsed();
        // Without a budget it would be the patience for each of the twelve, 24 s. The room above the
        // budget is for a machine that is busy.
        assert!(took >= budget && took < Duration::from_secs(12), "{took:?}");
        drop(holders);
    }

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

    /// A letter that `subst` made says where its folder really is; so does one for a share.
    #[test]
    fn without_links_a_path_starts_at_a_whole_drive_of_this_computer() {
        let root = folders("no-links-start", &["inside"]);
        let of = |real: Option<PathBuf>, path: &str| {
            let mut dir = Dir::hold(root.clone()).unwrap();
            (dir.real, dir.path) = (real, path.into());
            dir.is_whole_drive()
        };
        let inside = Some(root.join("inside"));
        assert_eq!(of(inside, r"\\?\X:\"), Err(Unsafe::Letter));
        assert_eq!(of(None, r"\\?\X:\"), Err(Unsafe::Nowhere));
        let share = Some(PathBuf::from(r"\\?\UNC\nas\share\"));
        assert_eq!(of(share.clone(), r"\\?\X:\"), Err(Unsafe::Network));
        assert_eq!(of(share, r"\\?\UNC\nas\share\"), Err(Unsafe::Network));
        // The drive of the test itself.
        let drive = &crate::paths::to_protocol(&root).unwrap()[..2];
        Dir::start(drive, &Budget::default().without_links()).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    /// Without links a folder counts only while the system says where it lies.
    #[test]
    fn without_links_a_folder_that_cannot_say_where_it_is_is_not_entered() {
        let root = folders("no-links-nowhere", &["inside"]);
        for (budget, entered) in [
            (Budget::default(), true),
            (Budget::default().without_links(), false),
        ] {
            let mut dir = Dir::hold_in(root.clone(), budget).unwrap();
            assert!(dir.open("inside").is_ok());
            dir.real = None;
            assert_eq!(dir.open("inside").is_ok(), entered);
            assert_eq!(dir.make("new").is_ok(), entered);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// Whoever gave the order could otherwise ask what lies in a folder that is closed to them.
    #[test]
    fn without_links_nothing_is_seen_behind_a_junction() {
        let root = folders("no-links-look", &["target", "elsewhere/inside"]);
        fs::write(root.join("elsewhere/kept"), b"x").unwrap();
        let path = root.join("target");
        let target = Dir::hold_in(path.clone(), Budget::default().without_links()).unwrap();
        make_junction(&path, &root.join("elsewhere")).unwrap();
        for name in ["inside", "kept"] {
            let seen = target.look(name).map(|found| found.is_some());
            let error = seen.expect_err(name);
            let why = error.get_ref().and_then(|inner| inner.downcast_ref());
            assert_eq!(why, Some(&Unsafe::Exchanged), "{name}");
        }
        assert_eq!(names_in(&root.join("elsewhere")).len(), 2);
        drop(target);
        fs::remove_dir(&path).unwrap();

        // What is there is seen as without the order, and looking leaves no trace.
        fs::create_dir_all(path.join("inside")).unwrap();
        fs::write(path.join("Long name.txt"), b"four").unwrap();
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let plain = Dir::hold(path.clone()).unwrap();
        let target = Dir::hold_in(path.clone(), Budget::default().without_links()).unwrap();
        for name in ["inside", "INSIDE", "long name.TXT", "missing"] {
            let [plain, strict] = [&plain, &target].map(|dir| {
                let found = dir.look(name).unwrap();
                found.map(|found| {
                    let Found {
                        kind,
                        key,
                        linked,
                        short,
                        ..
                    } = found;
                    (
                        kind,
                        key,
                        linked,
                        short,
                        found.modified_ns,
                        found.size,
                        found.exposed,
                    )
                })
            });
            assert_eq!(plain, strict, "{name}");
        }
        assert_eq!(names_in(&path).len(), 2, "no guard");
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
        drop((plain, target));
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
    fn names_are_the_same_in_another_case_only() {
        assert!(same_name("Ärger.TXT", "ärger.txt"));
        assert!(!same_name("longfilename.txt", "LONGFI~1.TXT"));
    }
}
