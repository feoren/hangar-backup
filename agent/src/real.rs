//! Where open files and folders lie on Windows, as the system says it and not as they were asked for.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io;
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::{Component, Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    DuplicateHandle, LocalFree, DUPLICATE_SAME_ACCESS, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES,
    ERROR_OPERATION_ABORTED, ERROR_SHARING_VIOLATION, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetAce, GetSecurityDescriptorDacl, GetSecurityDescriptorGroup,
    GetSecurityDescriptorOwner, GetTokenInformation, IsWellKnownSid, TokenUser,
    WinBuiltinAdministratorsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION, INHERIT_ONLY_ACE,
    OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, CreateFileW, FileFullDirectoryInfo, FileFullDirectoryRestartInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    BY_HANDLE_FILE_INFORMATION, CREATE_NEW, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_NORMAL,
    FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_FULL_DIR_INFO, FILE_NAME_NORMALIZED, FILE_NAME_OPENED, FILE_READ_ATTRIBUTES,
    FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA,
    FILE_WRITE_EA, MAXIMUM_REPARSE_DATA_BUFFER_SIZE, READ_CONTROL, VOLUME_NAME_DOS, VOLUME_NAME_NT,
    WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Ioctl::FSCTL_GET_REPARSE_POINT;
use windows_sys::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::SystemInformation::{OSVERSIONINFOEXW, OSVERSIONINFOW};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, IO_REPARSE_TAG_MOUNT_POINT,
    IO_REPARSE_TAG_SYMLINK, VER_NT_WORKSTATION,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcessToken,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
use windows_sys::Win32::System::IO::{CancelSynchronousIo, DeviceIoControl};

/// Whether `path` is one name below `folder`. The start of a share has no slash at its end, the
/// paths below it have one there, and to the standard library these are different.
pub fn lies_in(path: &Path, folder: &Path) -> bool {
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
pub fn real_path(file: &File) -> io::Result<PathBuf> {
    // Not every drive has a letter the system can tell, and not every share knows the names on its
    // disk. What is compared was asked for in the same way.
    path_as(file, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS)
        .or_else(|_| path_as(file, FILE_NAME_NORMALIZED | VOLUME_NAME_NT))
        .or_else(|_| path_as(file, FILE_NAME_OPENED | VOLUME_NAME_DOS))
}

/// Where an open file lies in the system's own names (`\Device\HarddiskVolumeShadowCopy3\...`),
/// the only form a shadow copy has.
pub fn real_path_nt(file: &File) -> io::Result<PathBuf> {
    path_as(file, FILE_NAME_NORMALIZED | VOLUME_NAME_NT)
}

fn path_as(file: &File, form: u32) -> io::Result<PathBuf> {
    let mut path = vec![0_u16; 512];
    loop {
        let room = u32::try_from(path.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: the handle is open for as long as `file` lives, and the call writes at most
        // `room` units into `path`.
        let length = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), room, form)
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

/// The names in an open folder, from the handle and not from a path that may lead elsewhere by now.
/// With an error it is not everything.
pub fn list(folder: &File) -> (Vec<OsString>, Option<io::Error>) {
    const NAME: usize = offset_of!(FILE_FULL_DIR_INFO, FileName);
    // Numbers of 8 bytes, because the entries begin at such.
    let mut buffer = vec![0_u64; 8 * 1024];
    let room = buffer.len() * size_of::<u64>();
    let mut names = Vec::new();
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        // SAFETY: the handle is open for as long as `folder` lives, and the call writes at most
        // `room` bytes into `buffer`.
        let read = unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                class,
                buffer.as_mut_ptr().cast(),
                room as u32,
            )
        };
        if read == 0 {
            let error = io::Error::last_os_error();
            let code = error.raw_os_error().map(i32::cast_unsigned);
            // Some file systems have not even "." in an empty folder.
            let over = code == Some(ERROR_NO_MORE_FILES)
                || (code == Some(ERROR_FILE_NOT_FOUND) && names.is_empty());
            return (names, (!over).then_some(error));
        }
        class = FileFullDirectoryInfo;
        let mut at = 0;
        loop {
            if at + size_of::<FILE_FULL_DIR_INFO>() > room {
                return (names, Some(io::ErrorKind::InvalidData.into()));
            }
            // SAFETY: the whole structure lies in `buffer`, as just checked, and every pattern of
            // bits is a value of these numbers.
            let (next, bytes) = unsafe {
                let entry = buffer.as_ptr().byte_add(at).cast::<FILE_FULL_DIR_INFO>();
                (
                    (&raw const (*entry).NextEntryOffset).read_unaligned() as usize,
                    (&raw const (*entry).FileNameLength).read_unaligned() as usize,
                )
            };
            if at + NAME + bytes > room {
                return (names, Some(io::ErrorKind::InvalidData.into()));
            }
            let name: Vec<u16> = (0..bytes / 2)
                // SAFETY: each of these units lies in `buffer`, as just checked.
                .map(|unit| unsafe {
                    let first = buffer.as_ptr().byte_add(at + NAME).cast::<u16>();
                    first.add(unit).read_unaligned()
                })
                .collect();
            let name = OsString::from_wide(&name);
            if name != "." && name != ".." {
                names.push(name);
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}

/// What belongs to Windows itself.
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// Every right to turn a folder into a link, to change where one leads, or to get these rights.
const CHANGES: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// Whether nobody who could not read it anyway decided where this link leads. The handle needs
/// `READ_CONTROL`.
pub fn is_link_trusted(link: &File) -> io::Result<bool> {
    // SAFETY: `own_user` hands over a valid SID.
    let system = own_user(|own| unsafe { IsWellKnownSid(own, WinLocalSystemSid) != 0 })?;
    may_follow(link, system)
}

/// The link has to belong to the system, the administrators or the user of this program. Whoever may
/// write to a folder can turn it into a link and it keeps its owner, so for an agent that reads
/// everything (`system`) nobody else may change it either.
fn may_follow(link: &File, system: bool) -> io::Result<bool> {
    with_security(link, |owner, list| {
        // SAFETY: `owner` points into the descriptor, which `with_security` frees after this.
        if owner.is_null() || !unsafe { is_trusted(owner) }? {
            return Ok(false);
        }
        // SAFETY: so does `list`.
        Ok(!system || unsafe { is_closed(list, CHANGES, false) }?)
    })
}

/// Hands the owner and the list of rights of an open file or folder to `ask`; both are valid only
/// for that long. The handle needs `READ_CONTROL`.
fn with_security<T>(
    file: &File,
    ask: impl FnOnce(PSID, *const ACL) -> io::Result<T>,
) -> io::Result<T> {
    let mut owner: PSID = ptr::null_mut();
    let mut list: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is open for as long as `file` lives, and the results outlive the call.
    let code = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            &raw mut list,
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code.cast_signed()));
    }
    let found = ask(owner, list);
    // SAFETY: the system allocated it above, and nothing uses it any more.
    unsafe { LocalFree(descriptor) };
    found
}

/// Every right to read what is in a file.
const READS: u32 = FILE_READ_DATA | GENERIC_READ | GENERIC_ALL;

/// What a folder's rights add beyond [`CHANGES`]: to delete or rename what lies in it.
const FOLDER_CHANGES: u32 = CHANGES | FILE_DELETE_CHILD;

/// Whether somebody else than [`exposure`] trusts can put something else in the place of what
/// lies in `folder`: delete or rename it there, or rename the folder itself, which the root of a
/// drive cannot be. To add something new beside it does not count. The handle needs `READ_CONTROL`.
pub fn others_replace_in(folder: &File, root: bool) -> io::Result<bool> {
    let mut rights = FILE_DELETE_CHILD | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;
    if !root {
        rights |= DELETE;
    }
    with_security(folder, |owner, list| {
        // SAFETY: both point into the descriptor, which `with_security` frees after this.
        unsafe { Ok(owner.is_null() || !is_trusted(owner)? || !is_closed(list, rights, false)?) }
    })
}

/// Who besides the system, the administrators and the agent's own user has a say over a file or
/// folder. What is denied to somebody is not looked at, so this can only be too strict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exposure {
    /// The owner can always change the rules, so he decides who else may.
    pub owner_is_other: bool,
    /// Somebody else may change the content, or the rules, or take it away.
    pub others_change: bool,
    /// Somebody else may read the content.
    pub others_read: bool,
}

/// Asks the open `file` (or folder, with `folder`) who may do what with it. The handle needs
/// `READ_CONTROL`.
pub fn exposure(file: &File, folder: bool) -> io::Result<Exposure> {
    with_security(file, |owner, list| {
        // SAFETY: both point into the descriptor, which `with_security` frees after this.
        unsafe {
            Ok(Exposure {
                owner_is_other: owner.is_null() || !is_trusted(owner)?,
                others_change: match folder {
                    true => !is_closed(list, FOLDER_CHANGES, true)?,
                    false => !is_closed(list, CHANGES, false)?,
                },
                others_read: !is_closed(list, READS, false)?,
            })
        }
    })
}

/// Opens what lies at `path` itself to ask about its rules, never through a link: `None` when it
/// is one.
fn open_itself(path: &Path) -> io::Result<Option<File>> {
    const REPARSE_POINT: u32 = 0x400;
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let link = file.metadata()?.file_attributes() & REPARSE_POINT != 0;
    Ok((!link).then_some(file))
}

/// As [`exposure`] for what lies at `path`, which is looked at itself and never through a link:
/// `None` when it is one.
#[cfg(test)]
pub fn exposure_at(path: &Path, folder: bool) -> io::Result<Option<Exposure>> {
    open_itself(path)?
        .map(|file| exposure(&file, folder))
        .transpose()
}

/// Whether whoever signs in to this computer, or comes over the network, may read or change the
/// folder or what is made in it: what lies there is for everybody then, not for some account. A
/// single other account does not count, the user of a profile is one for the agent as a service.
pub fn open_to_all(folder: &File) -> io::Result<bool> {
    with_security(folder, |_, list| {
        // SAFETY: the list points into the descriptor, which `with_security` frees after this.
        let closed = unsafe {
            all_granted_to(list, READS | FOLDER_CHANGES, true, |sid| {
                // SAFETY: the SID lies in the list.
                Ok(text_of(sid).is_none_or(|sid| !is_everybody(&sid)))
            })?
        };
        Ok(!closed)
    })
}

/// As [`open_to_all`] for the folder at `path`, which is looked at itself: a link is not one.
pub fn open_to_all_at(path: &Path) -> io::Result<bool> {
    open_itself(path)?.map_or(Ok(false), |folder| open_to_all(&folder))
}

/// The groups that stand for whoever is there: everyone, local, network, interactive, anonymous,
/// authenticated users, remote interactive, users, guests and the users and guests of a domain.
fn is_everybody(sid: &str) -> bool {
    const GROUPS: [&str; 13] = [
        "S-1-1-0",
        "S-1-2-0",
        "S-1-5-2",
        "S-1-5-4",
        "S-1-5-7",
        "S-1-5-11",
        "S-1-5-14",
        "S-1-5-32-545",
        "S-1-5-32-546",
        // Any local account, this organization, whoever is at the console, and the group that
        // older domains give everybody.
        "S-1-5-113",
        "S-1-5-15",
        "S-1-2-1",
        "S-1-5-32-554",
    ];
    let domain = sid.starts_with("S-1-5-21-") && (sid.ends_with("-513") || sid.ends_with("-514"));
    domain || GROUPS.contains(&sid)
}

/// How many names a file has: more than one when it is a hard link. The handle needs
/// `FILE_READ_ATTRIBUTES`.
pub fn names_of(file: &File) -> io::Result<u32> {
    // SAFETY: an all-zero structure is a valid value of it.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for as long as `file` lives, and the call writes into `info`.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.nNumberOfLinks)
}

/// Another program that holds a file back with an oplock gets asked to let go when the agent opens
/// it, and the open waits for the answer. The system sets no limit that a program in need could
/// count on, and a program that never answers, which any user may write for the files they own,
/// would hold up a whole run. So the wait is cut off.
struct Watch {
    waiting: Mutex<Vec<Waiting>>,
    changed: Condvar,
    /// A cancel has come back.
    returned: Condvar,
    /// How soon a wait that is past its time is looked at again.
    again: Duration,
}

struct Waiting {
    id: u64,
    /// A handle of the thread that waits, which is open for as long as this entry is here.
    thread: usize,
    /// From then on it is cancelled.
    due: Instant,
    /// When it is looked at next.
    look: Instant,
    /// The processor time of the thread, and since when it has not grown.
    quiet: Option<(u64, Instant)>,
    /// Cancels that have not come back yet, and when the last one went out.
    out: u32,
    asked: Instant,
    cancelled: bool,
    /// The work is done, and only cancels that are out are waited for.
    over: bool,
}

/// How soon a wait that is due is looked at again.
const AGAIN: Duration = Duration::from_millis(10);
/// How long a thread must not have run to count as waiting. A cancel hits whatever the system is
/// doing for the thread at that moment: an open that is still on its way to the file would end before
/// whoever holds it was ever asked to let go, and be reported as held by another program. A thread
/// that is ready but not scheduled gets no time either, so on a very busy machine that can still
/// happen; the file is then reported as held, never read in part.
const STILL: Duration = Duration::from_millis(20);
/// Then it is cancelled whatever its processor time says. Only a wait that the system does not end,
/// as on a share, lasts longer.
const HARD: Duration = Duration::from_secs(1);
/// A cancel that has not come back by then is followed by another one.
const UNANSWERED: Duration = Duration::from_millis(500);

/// The processor time the thread has had. One that waits gets none.
fn processor_time(thread: usize) -> u64 {
    let mut cycles = 0;
    // SAFETY: the handle is open as long as its entry is there, see `Watched::end`, and the call
    // writes into `cycles`.
    let read = unsafe { QueryThreadCycleTime(thread as HANDLE, &raw mut cycles) };
    // Without an answer it counts as waiting.
    if read == 0 {
        0
    } else {
        cycles
    }
}

fn lock(waiting: &Mutex<Vec<Waiting>>) -> MutexGuard<'_, Vec<Waiting>> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The entry of one call of [`bounded`], which goes when this does, also when `work` panics: the
/// watch must never use the handle of a thread that has ended.
struct Watched {
    watch: &'static Watch,
    id: u64,
}

impl Watched {
    /// Takes the entry away. Whether the wait was cancelled; `false` once it is gone.
    fn end(&self) -> bool {
        let mut waiting = lock(&self.watch.waiting);
        // A cancel that is still out would hit whatever this thread does next.
        while let Some(at) = waiting.iter().position(|entry| entry.id == self.id) {
            waiting[at].over = true;
            if waiting[at].out == 0 {
                return waiting.swap_remove(at).cancelled;
            }
            waiting = self
                .watch
                .returned
                .wait(waiting)
                .unwrap_or_else(PoisonError::into_inner);
        }
        false
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        self.end();
    }
}

/// The thread that cancels what waits too long, `None` when there is none and nothing can be cut off.
fn watch() -> Option<&'static Watch> {
    static WATCH: OnceLock<Option<&'static Watch>> = OnceLock::new();
    *WATCH.get_or_init(|| start_watch(AGAIN))
}

/// A thread of its own that cancels what waits too long.
fn start_watch(again: Duration) -> Option<&'static Watch> {
    let watch: &'static Watch = Box::leak(Box::new(Watch {
        waiting: Mutex::new(Vec::new()),
        changed: Condvar::new(),
        returned: Condvar::new(),
        again,
    }));
    let started = std::thread::Builder::new()
        .name("oplock-watch".into())
        .spawn(move || watch_over(watch));
    started.ok().map(|_| watch)
}

/// Cancels on a thread of its own: the call does not come back while the system cannot end the
/// wait, and nothing else may stand still meanwhile.
fn cancel(watch: &'static Watch, id: u64, thread: usize) -> bool {
    let cancelling = move || {
        // SAFETY: the handle stays open while its entry is there, which `Watched::end` keeps until
        // this cancel has come back. A thread that is not waiting for the system is not touched.
        let hit = unsafe { CancelSynchronousIo(thread as HANDLE) } != 0;
        let mut waiting = lock(&watch.waiting);
        if let Some(entry) = waiting.iter_mut().find(|entry| entry.id == id) {
            entry.out -= 1;
            entry.cancelled |= hit;
        }
        drop(waiting);
        watch.returned.notify_all();
    };
    let started = std::thread::Builder::new()
        .name("oplock-cancel".into())
        .stack_size(64 * 1024)
        .spawn(cancelling);
    started.is_ok()
}

fn watch_over(watch: &'static Watch) {
    let mut waiting = lock(&watch.waiting);
    loop {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        // Also after a cancel: `work` may wait again, as a rename that opens first.
        for entry in waiting.iter_mut() {
            if entry.look <= now {
                let time = processor_time(entry.thread);
                let since = match entry.quiet {
                    Some((before, since)) if before == time => since,
                    _ => {
                        entry.quiet = Some((time, now));
                        now
                    }
                };
                // The second also when the thread has run at every look.
                let waits = now.duration_since(since) >= STILL || now >= entry.due + HARD;
                // A cancel that does not come back keeps its thread. A second one has released
                // such a first one; more would only pile up, on a share without end.
                // Once the work is done a new one has nothing left to end, and the thread would wait
                // for it as well; only one that is stuck still gets its second.
                let free = match entry.out {
                    0 => !entry.over,
                    1 => now >= entry.asked + UNANSWERED,
                    _ => false,
                };
                if now >= entry.due && waits && free && cancel(watch, entry.id, entry.thread) {
                    entry.out += 1;
                    entry.asked = now;
                    entry.quiet = None;
                }
                entry.look = now + watch.again;
            }
            next = Some(next.map_or(entry.look, |at| at.min(entry.look)));
        }
        waiting = match next {
            Some(at) => watch
                .changed
                .wait_timeout(waiting, at.saturating_duration_since(now)),
            None => watch
                .changed
                .wait_timeout(waiting, Duration::from_secs(3600)),
        }
        .unwrap_or_else(PoisonError::into_inner)
        .0;
    }
}

thread_local! {
    /// A handle of this thread that the watch may use from another one.
    static THIS_THREAD: io::Result<OwnedHandle> = {
        let mut copy = ptr::null_mut();
        // SAFETY: both pseudo handles are always valid, and `copy` outlives the call.
        let made = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                GetCurrentThread(),
                GetCurrentProcess(),
                &raw mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        match made {
            0 => Err(io::Error::last_os_error()),
            // SAFETY: the call has just made the handle, and nothing else closes it.
            _ => Ok(unsafe { OwnedHandle::from_raw_handle(copy) }),
        }
    };
}

/// Programs that keep a file back with an oplock answer within moments, unless somebody wants the
/// backup or restore to wait. A file that is not given up by then is one that another program holds.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// The most that waiting in vain for files that other programs hold may cost in all during one run
/// or restore, and what each wait may still last when that is used up: enough for a program that
/// answers in moments.
pub const BUDGET: Duration = Duration::from_secs(60);
const LEAST: Duration = Duration::from_millis(20);

/// As [`bounded`], with a budget of its own: `spent` is what the waits that were cut off have cost
/// so far, in nanoseconds, and each cut-off adds to it. What was waited in vain is gone from what
/// may still be waited.
pub fn bounded_in<T>(
    patience: Duration,
    budget: Duration,
    spent: &AtomicU64,
    work: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let used = Duration::from_nanos(spent.load(Ordering::Relaxed));
    let patience = patience.min(budget.saturating_sub(used)).max(LEAST);
    let begun = Instant::now();
    let result = bounded(patience, work);
    if result.is_err() && begun.elapsed() >= patience {
        let nanos = u64::try_from(begun.elapsed().as_nanos()).unwrap_or(u64::MAX);
        spent.fetch_add(nanos, Ordering::Relaxed);
    }
    result
}

/// Runs `work`, which opens a file: the agent's own part of it must not do more than that. When it
/// waits for another program longer than `patience` the wait is cancelled and the result is the
/// error of a file that another program holds (`ERROR_SHARING_VIOLATION`), which is what it is.
pub fn bounded<T>(patience: Duration, work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    bounded_by(watch(), patience, work)
}

fn bounded_by<T>(
    watch: Option<&'static Watch>,
    patience: Duration,
    work: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let Some(watch) = watch else {
        return work();
    };
    let thread =
        THIS_THREAD.with(|thread| thread.as_ref().ok().map(|handle| handle.as_raw_handle()));
    let Some(thread) = thread else {
        return work();
    };
    let id = COUNT.fetch_add(1, Ordering::Relaxed);
    let watched = {
        let mut waiting = lock(&watch.waiting);
        let now = Instant::now();
        waiting.push(Waiting {
            id,
            thread: thread as usize,
            due: now + patience,
            // Looked at a little before, so the cut-off is not late.
            look: now + patience.saturating_sub(STILL),
            quiet: None,
            out: 0,
            asked: now,
            cancelled: false,
            over: false,
        });
        watch.changed.notify_one();
        Watched { watch, id }
    };
    let result = work();
    let cancelled = watched.end();
    drop(watched);
    match result {
        Err(error)
            if cancelled && error.raw_os_error() == Some(ERROR_OPERATION_ABORTED.cast_signed()) =>
        {
            Err(io::Error::from_raw_os_error(
                ERROR_SHARING_VIOLATION.cast_signed(),
            ))
        }
        result => result,
    }
}

/// The owner, whoever that is.
const OWNER_RIGHTS: &str = "S-1-3-4";

/// Whoever makes a file or folder, as a name in a rule that is handed on to what is made.
const CREATOR_OWNER: &str = "S-1-3-0";

/// Whether nobody but those trusted has one of the rights in `rights`. What is denied to somebody
/// is not looked at: that can only be too strict. With `inherited` the rules that are only handed on
/// to what is made in the folder count too, because what a restore makes there gets them.
///
/// # Safety
/// `list` has to be null or a valid list.
unsafe fn is_closed(list: *const ACL, rights: u32, inherited: bool) -> io::Result<bool> {
    // SAFETY: the caller vouches for the list, and the SIDs handed on lie in it.
    unsafe {
        all_granted_to(list, rights, inherited, |sid| {
            // SAFETY: as above.
            let text = text_of(sid);
            let own = matches!(text.as_deref(), Some(OWNER_RIGHTS | CREATOR_OWNER));
            Ok(own || is_trusted(sid)?)
        })
    }
}

/// Whether `list` grants none of `rights` to anybody but those `fine` accepts.
///
/// # Safety
/// `list` has to be null or a valid list.
unsafe fn all_granted_to(
    list: *const ACL,
    rights: u32,
    inherited: bool,
    fine: impl Fn(PSID) -> io::Result<bool>,
) -> io::Result<bool> {
    // Without a list everybody may do everything.
    if list.is_null() {
        return Ok(false);
    }
    // SAFETY: the caller vouches for the list.
    for index in 0..u32::from(unsafe { (*list).AceCount }) {
        let mut entry = ptr::null_mut();
        // SAFETY: as above, and the call writes the address of an entry of this list.
        if unsafe { GetAce(list, index, &raw mut entry) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: every entry begins with this header.
        let header = unsafe { entry.cast::<ACE_HEADER>().read_unaligned() };
        let flags = u32::from(header.AceFlags);
        // Only for what is made in the folder later.
        let handed_on = flags & (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) != 0;
        if flags & INHERIT_ONLY_ACE != 0 && !(inherited && handed_on) {
            continue;
        }
        match u32::from(header.AceType) {
            ACCESS_ALLOWED_ACE_TYPE => {}
            ACCESS_DENIED_ACE_TYPE => continue,
            // Conditions and the like, which files hardly have.
            _ => return Ok(false),
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: an entry of this type has this structure, with the SID at its end.
        let (mask, sid) = unsafe {
            let mask = (&raw const (*entry).Mask).read_unaligned();
            (mask, (&raw mut (*entry).SidStart).cast())
        };
        if mask & rights != 0 && !fine(sid)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn wide_text(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Where an open link leads, from the handle: its path may have another one by now. The same as
/// `std::fs::read_link`.
pub fn link_target(link: &File) -> io::Result<PathBuf> {
    // Numbers of 4 bytes, because the structure begins at such.
    let mut buffer = vec![0_u32; MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize / 4];
    let mut length = 0;
    // SAFETY: the handle is open for as long as `link` lives, and the call writes at most the size
    // of `buffer` into it.
    let read = unsafe {
        DeviceIoControl(
            link.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            ptr::null(),
            0,
            buffer.as_mut_ptr().cast(),
            MAXIMUM_REPARSE_DATA_BUFFER_SIZE,
            &raw mut length,
            ptr::null_mut(),
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let bytes: Vec<u8> = buffer.iter().flat_map(|part| part.to_ne_bytes()).collect();
    let bytes = &bytes[..bytes.len().min(length as usize)];
    target_in(bytes).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// Reads `REPARSE_DATA_BUFFER`: the kind, two lengths, then for both kinds of links the place and
/// length of the target and of a text for people, and for symbolic links flags.
fn target_in(data: &[u8]) -> Option<PathBuf> {
    let number = |at: usize| {
        let bytes = data.get(at..at + 2)?;
        Some(usize::from(u16::from_le_bytes([bytes[0], bytes[1]])))
    };
    let tag = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
    let names = match tag {
        IO_REPARSE_TAG_MOUNT_POINT => 16,
        IO_REPARSE_TAG_SYMLINK => 20,
        _ => return None,
    };
    let begin = names + number(8)?;
    let name = data.get(begin..begin + number(10)?)?;
    let units: Vec<u16> = name
        .chunks(2)
        .map(|unit| Some(u16::from_le_bytes(unit.try_into().ok()?)))
        .collect::<Option<_>>()?;
    let is = |at: usize, text: &str| {
        units
            .get(at..)
            .is_some_and(|rest| rest.starts_with(&wide_text(text)))
    };
    // `\??\` is how the kernel writes `\\?\`, and a path with a drive or a server needs neither.
    let (before, rest) = match () {
        () if is(0, r"\??\UNC\") => (r"\\", &units[8..]),
        () if is(0, r"\??\") && is(5, ":") => ("", &units[4..]),
        () if is(0, r"\??\") => (r"\\?\", &units[4..]),
        () => ("", &units[..]),
    };
    let mut name = wide_text(before);
    name.extend(rest);
    Some(OsString::from_wide(&name).into())
}

/// # Safety
/// `sid` has to be a valid one.
unsafe fn is_trusted(sid: PSID) -> io::Result<bool> {
    // SAFETY: the caller vouches for `sid`.
    let known = unsafe {
        IsWellKnownSid(sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(sid, WinBuiltinAdministratorsSid) != 0
            || text_of(sid).as_deref() == Some(TRUSTED_INSTALLER)
    };
    // SAFETY: as above, and `own_user` hands over a valid one.
    Ok(known || own_user(|own| unsafe { EqualSid(own, sid) != 0 })?)
}

/// # Safety
/// `sid` has to be a valid one.
unsafe fn text_of(sid: PSID) -> Option<String> {
    let mut text = ptr::null_mut();
    // SAFETY: the caller vouches for `sid`, and the call writes the address of a string.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return None;
    }
    let mut length = 0;
    // SAFETY: the string ends with a zero, nothing is read behind that, and it is freed only after
    // its last use.
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
        let found = String::from_utf16(std::slice::from_raw_parts(text, length)).ok();
        LocalFree(text.cast());
        found
    }
}

/// Asks about the user of this program, whose SID is valid only for that long.
fn own_user(ask: impl FnOnce(PSID) -> bool) -> io::Result<bool> {
    let mut token = ptr::null_mut();
    // SAFETY: the handle of this process is always valid, and `token` outlives the call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above has just made the handle, and nothing else closes it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    // Room for the structure and the longest SID behind it, at an address fit for pointers.
    let mut user = [0_u64; 32];
    let mut length = 0;
    // SAFETY: the token is open, and the call writes at most the size of `user` into it.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &raw mut length,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above has put the structure there, and its SID points into `user`.
    let own = unsafe { user.as_ptr().cast::<TOKEN_USER>().read() };
    Ok(ask(own.User.Sid))
}

/// Who may do what, read from SDDL.
struct Rules(PSECURITY_DESCRIPTOR);

impl Rules {
    fn parse(text: &str) -> io::Result<Self> {
        let text = wide(text.as_ref());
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
        match parsed {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(Self(descriptor)),
        }
    }
}

impl Drop for Rules {
    fn drop(&mut self) {
        // SAFETY: the system allocated it for `parse`, and nothing uses it any more.
        unsafe { LocalFree(self.0) };
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Makes a folder with these rules (SDDL) about who may do what, and nothing from the folder above
/// unless they say so.
pub fn make_folder(path: &Path, rules: &str) -> io::Result<()> {
    let rules = Rules::parse(rules)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rules.0,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str());
    // SAFETY: the path ends with a zero, and the attributes and their descriptor outlive the call.
    match unsafe { CreateDirectoryW(path.as_ptr(), &raw const attributes) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Calls `work` with `SECURITY_ATTRIBUTES` that hold these rules (SDDL), for a call of another crate.
/// The pointer is valid only inside of it.
pub fn with_rules<T>(
    rules: &str,
    work: impl FnOnce(*mut std::ffi::c_void) -> io::Result<T>,
) -> io::Result<T> {
    let rules = Rules::parse(rules)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rules.0,
        bInheritHandle: 0,
    };
    work((&raw mut attributes).cast())
}

/// Makes a new file, for reading and writing, with these rules (SDDL) from the first moment on:
/// nobody else can open it in between, and it is shared neither for deleting nor for renaming.
/// Fails when the name is taken, and never follows a link.
pub fn create_file(path: &Path, rules: &str) -> io::Result<File> {
    let rules = Rules::parse(rules)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rules.0,
        bInheritHandle: 0,
    };
    let path = wide(path.as_os_str());
    // SAFETY: the path ends with a zero, and the attributes and their descriptor outlive the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &raw const attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is new, valid and owned by nobody else.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(handle) }))
}

/// As [`make_folder`], for a folder that is there already, and for what it hands on to everything in
/// it. Fails for a link.
pub fn set_rules(path: &Path, rules: &str) -> io::Result<()> {
    let rules = Rules::parse(rules)?;
    let parts = rules.parts()?;
    let folder = OpenOptions::new()
        .access_mode(parts.access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !folder.metadata()?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    parts.put(&folder)
}

/// As [`set_rules`], for a file or folder that is open already, on that handle. It needs `WRITE_DAC`
/// (and `WRITE_OWNER` when the rules name an owner or group).
pub fn set_rules_on(file: &File, rules: &str) -> io::Result<()> {
    let rules = Rules::parse(rules)?;
    rules.parts()?.put(file)
}

/// What a set of rules says, as the calls that set them want it. Valid as long as the rules.
struct Parts {
    what: u32,
    /// What a handle needs to have to set them.
    access: u32,
    owner: PSID,
    group: PSID,
    list: *mut ACL,
}

impl Rules {
    fn parts(&self) -> io::Result<Parts> {
        let (mut owner, mut group) = (ptr::null_mut(), ptr::null_mut());
        let mut list: *mut ACL = ptr::null_mut();
        let (mut present, mut defaulted) = (0, 0);
        // SAFETY: the descriptor is valid as long as `self` lives, and the results, which point into
        // it, outlive the calls.
        let read = unsafe {
            GetSecurityDescriptorOwner(self.0, &raw mut owner, &raw mut defaulted) != 0
                && GetSecurityDescriptorGroup(self.0, &raw mut group, &raw mut defaulted) != 0
                && GetSecurityDescriptorDacl(
                    self.0,
                    &raw mut present,
                    &raw mut list,
                    &raw mut defaulted,
                ) != 0
        };
        if !read {
            return Err(io::Error::last_os_error());
        }
        // Without a list everybody may do everything.
        if present == 0 || list.is_null() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        let mut access = FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC;
        if !owner.is_null() {
            what |= OWNER_SECURITY_INFORMATION;
            access |= WRITE_OWNER;
        }
        if !group.is_null() {
            what |= GROUP_SECURITY_INFORMATION;
            access |= WRITE_OWNER;
        }
        Ok(Parts {
            what,
            access,
            owner,
            group,
            list,
        })
    }
}

impl Parts {
    fn put(&self, file: &File) -> io::Result<()> {
        // SAFETY: the handle is open, and everything the pointers lead to lives as long as the rules
        // that `self` was made from, which the caller keeps.
        let code = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                self.what,
                self.owner,
                self.group,
                self.list,
                ptr::null(),
            )
        };
        match code {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code.cast_signed())),
        }
    }
}

/// Who owns an open file or folder, as the text of its SID. The handle needs `READ_CONTROL`.
pub fn owner_text(file: &File) -> io::Result<Option<String>> {
    // SAFETY: the owner lives as long as `with_security` keeps the descriptor.
    with_security(file, |owner, _| Ok(unsafe { text_of(owner) }))
}

/// The user of this program's token, as the text of its SID. For an administrator who installs with
/// elevated rights that is the same user as without them.
pub fn user_text() -> io::Result<String> {
    let mut found = None;
    // SAFETY: `own_user` hands over a valid SID, which is used only inside the call.
    own_user(|own| {
        found = unsafe { text_of(own) };
        true
    })?;
    found.ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// Libraries come from the system's folder only and not from the one this program lies in: there
/// somebody could have put one of theirs, for an administrator to start.
pub fn only_system_libraries() {
    // SAFETY: the call takes a number and changes only where libraries are looked for later.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Version and build of Windows, as `(10, 0, 26100)`, and whether it is one for servers.
pub fn windows_version() -> Option<((u32, u32, u32), bool)> {
    let mut info = OSVERSIONINFOEXW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
        ..Default::default()
    };
    // SAFETY: the longer structure may stand for the shorter one when it names its own size, and it
    // outlives the call.
    let status = unsafe { RtlGetVersion((&raw mut info).cast::<OSVERSIONINFOW>()) };
    let version = (info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber);
    let server = u32::from(info.wProductType) != VER_NT_WORKSTATION;
    (status == 0).then_some((version, server))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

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

    /// A cancel that comes while `work` waits for nothing, here between two steps, does not use up
    /// the cut-off: the open that waits after it is cancelled all the same.
    #[test]
    fn a_wait_that_begins_after_the_deadline_is_cut_off_too() {
        let dir = TempDir::new("real-bounded-late");
        let patience = Duration::from_millis(200);
        // A busy machine can let the cut-off hit the open before it reaches the file, see the next
        // test, so it gets more than one try to get there.
        let asked = (0..5).any(|n| {
            let held = dir.path().join(format!("held{n}"));
            std::fs::write(&held, "theirs").unwrap();
            let holder = crate::testutil::oplock::Holder::new(&held);
            let begun = Instant::now();
            let error = bounded(patience, || {
                std::thread::sleep(patience * 2);
                OpenOptions::new().read(true).open(&held)
            })
            .unwrap_err();
            assert_eq!(
                error.raw_os_error(),
                Some(ERROR_SHARING_VIOLATION.cast_signed())
            );
            assert!(
                begun.elapsed() < Duration::from_secs(5),
                "{:?}",
                begun.elapsed()
            );
            holder.is_asked(0)
        });
        assert!(asked, "no open reached the file");
    }

    /// The cut-off must hit a wait, not an open that is still on its way to the file: cut there,
    /// nobody was ever asked to let go. A watch that looks without a pause hits that moment every
    /// time.
    #[test]
    fn an_open_that_is_still_on_its_way_is_not_cancelled() {
        let dir = TempDir::new("real-bounded-on-the-way");
        let eager = start_watch(Duration::ZERO);
        let mut unasked = 0;
        for n in 0..500 {
            let held = dir.path().join(format!("held{n}"));
            std::fs::write(&held, "theirs").unwrap();
            let holder = crate::testutil::oplock::Holder::new(&held);
            let patience = Duration::from_millis(1);
            let error = bounded_by(eager, patience, || {
                std::thread::sleep(patience * 2);
                OpenOptions::new().read(true).open(&held)
            })
            .unwrap_err();
            assert_eq!(
                error.raw_os_error(),
                Some(ERROR_SHARING_VIOLATION.cast_signed())
            );
            unasked += u32::from(!holder.is_asked(0));
        }
        // A thread that a busy machine does not let run looks as if it waited, so a few may happen.
        // Without the look at the processor time it is a third to a half of them.
        assert!(
            unasked <= 25,
            "{unasked} of 500 opens never reached the file"
        );
    }

    /// Work may wait more than once, as a rename that opens first: a cancel that ended one wait
    /// does not use up the cut-off for the next.
    #[test]
    fn every_wait_of_the_work_is_cut_off() {
        let (done, ended) = std::sync::mpsc::channel();
        let dir = TempDir::new("real-bounded-twice");
        let held = dir.path().join("held");
        std::fs::write(&held, "theirs").unwrap();
        std::thread::spawn(move || {
            let holder = crate::testutil::oplock::Holder::new(&held);
            let (mut empty, _writer) = std::io::pipe().unwrap();
            let result = bounded(Duration::from_millis(100), || {
                let _ = std::io::Read::read(&mut empty, &mut [0]);
                OpenOptions::new().read(true).open(&held)
            });
            done.send(result.map(drop).map_err(|e| e.raw_os_error()))
                .unwrap();
            drop(holder);
        });
        let result = ended.recv_timeout(Duration::from_secs(10));
        assert_eq!(
            result.expect("the second wait was never cut off"),
            Err(Some(ERROR_SHARING_VIOLATION.cast_signed()))
        );
    }

    /// The thread that waits for its cancels looks like one that waits for a file. It must not get
    /// more and more of them, but one that is stuck needs its second all the same.
    #[test]
    fn work_that_is_done_gets_no_new_cancel() {
        let watch = start_watch(Duration::from_millis(1)).unwrap();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        // Waits for nothing a cancel could end.
        let idle = std::thread::spawn(move || stopped.recv());
        let entry = |out| {
            let now = Instant::now();
            let entry = Waiting {
                id: 0,
                thread: idle.as_raw_handle() as usize,
                due: now,
                look: now,
                quiet: None,
                out,
                asked: now,
                cancelled: false,
                over: true,
            };
            *lock(&watch.waiting) = vec![entry];
            watch.changed.notify_one();
            now
        };
        let asked = |watch: &Watch| lock(&watch.waiting)[0].asked;

        let begun = entry(0);
        std::thread::sleep(STILL * 10);
        assert_eq!(asked(watch), begun, "work that is done was cancelled");

        let begun = entry(1);
        let mut second = begun;
        while second == begun && begun.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(AGAIN);
            second = asked(watch);
        }
        assert!(
            second >= begun + UNANSWERED,
            "no second cancel, or too soon"
        );
        // The handle may close only once no cancel uses it.
        while lock(&watch.waiting)[0].out > 1 {
            std::thread::sleep(AGAIN);
        }
        lock(&watch.waiting).clear();
        drop(stop);
        let _ = idle.join().unwrap();
    }

    /// On a share a cancel does not end the wait for a held file and does not come back either:
    /// each one is a thread that stands still, and there may never be more than two for one wait.
    #[test]
    fn a_wait_that_cannot_be_cancelled_does_not_pile_up_threads() {
        let dir = TempDir::new("real-share-cancel");
        let held = dir.path().join("held");
        std::fs::write(&held, "theirs").unwrap();
        let local = held.to_str().unwrap().replace(r"\\?\", "");
        let (drive, rest) = local.split_at(2);
        let share = PathBuf::from(format!(r"\\localhost\{}${rest}", &drive[..1]));
        if std::fs::metadata(&share).is_err() {
            eprintln!("skipped: the drive cannot be reached as a share by this user");
            return;
        }
        let holder = crate::testutil::oplock::Holder::new(&held);
        let watch = start_watch(AGAIN).unwrap();
        let work = std::thread::spawn(move || {
            bounded_by(Some(watch), Duration::from_millis(50), || {
                OpenOptions::new().read(true).open(&share)
            })
            .map(drop)
        });
        let begun = Instant::now();
        let mut most = 0;
        while begun.elapsed() < Duration::from_secs(4) && !work.is_finished() {
            let out = lock(&watch.waiting).iter().map(|entry| entry.out).max();
            most = most.max(out.unwrap_or(0));
            std::thread::sleep(Duration::from_millis(20));
        }
        holder.release();
        // Whether it was cut off or got the file once that was free does not matter here.
        let _ = work.join().unwrap();
        assert!(most <= 2, "{most} cancels were out at once");
    }

    /// Work that waits only for a moment at a time never looks as if it stood still. It is cut off
    /// all the same, a while after its time.
    #[test]
    fn work_that_never_stands_still_is_cut_off_too() {
        let (mut reader, mut writer) = std::io::pipe().unwrap();
        let feeding = std::thread::spawn(move || {
            while std::io::Write::write_all(&mut writer, &[0]).is_ok() {
                let fed = Instant::now();
                while fed.elapsed() < Duration::from_millis(1) {
                    std::hint::spin_loop();
                }
            }
        });
        let patience = Duration::from_millis(100);
        let begun = Instant::now();
        let result = bounded(patience, || {
            while begun.elapsed() < Duration::from_secs(10) {
                std::io::Read::read_exact(&mut reader, &mut [0])?;
            }
            Ok(())
        });
        let took = begun.elapsed();
        drop(reader);
        feeding.join().unwrap();
        assert!(took < patience + HARD + Duration::from_secs(3), "{took:?}");
        assert_eq!(
            result.unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION.cast_signed())
        );
    }

    #[test]
    fn the_groups_of_whoever_is_there_are_known() {
        for sid in [
            "S-1-1-0",
            "S-1-5-11",
            "S-1-5-113",
            "S-1-5-15",
            "S-1-2-1",
            "S-1-5-32-545",
            "S-1-5-32-554",
            "S-1-5-21-1-2-3-513",
        ] {
            assert!(is_everybody(sid), "{sid}");
        }
        for sid in [
            "S-1-5-18",
            "S-1-5-32-544",
            "S-1-5-21-1-2-3-1001",
            "S-1-5-114",
        ] {
            assert!(!is_everybody(sid), "{sid}");
        }
    }

    /// The watch must not keep the handle of a thread whose work has panicked.
    #[test]
    fn a_panic_in_the_work_leaves_no_entry_behind() {
        let id = std::thread::spawn(|| {
            let caught = std::panic::catch_unwind(|| {
                bounded::<()>(Duration::from_secs(60), || panic!("in the work"))
            });
            assert!(caught.is_err());
        });
        id.join().unwrap();
        let watch = watch().unwrap();
        // Other tests may have entries of their own, but none of a thread that has ended.
        let left = lock(&watch.waiting)
            .iter()
            .filter(|entry| entry.due > Instant::now() + Duration::from_secs(30))
            .count();
        assert_eq!(left, 0);
    }

    /// As for the folder of the secrets, when somebody has made it before.
    #[test]
    fn a_folder_that_is_there_gets_the_rules_too() {
        let dir = TempDir::new("real-rules");
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("before"), "").unwrap();
        // Everybody may look, and nobody may read or write.
        set_rules(&folder, "D:P(A;OICI;0x120080;;;WD)").unwrap();
        for name in ["before", "after"] {
            let denied = std::fs::write(folder.join(name), "").unwrap_err();
            assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied, "{name}");
        }
        set_rules(&folder, "D:P(A;OICI;FA;;;WD)").unwrap();
        std::fs::write(folder.join("before"), "").unwrap();
        // Without rules it would be open to everybody.
        set_rules(&folder, "O:BA").unwrap_err();
    }

    fn itself(path: &Path) -> File {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .unwrap()
    }

    /// Somebody who may write to a folder of an administrator can turn it into a link, and the
    /// administrator still owns it.
    #[test]
    fn the_system_follows_no_link_others_may_change() {
        let dir = TempDir::new("real-link");
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        // Everybody is named in each, so that this test can clean up.
        for (rules, closed) in [
            ("D:P(A;;FR;;;WD)(A;;FA;;;SY)(A;;FA;;;BA)", true),
            ("D:P(A;;FR;;;WD)(A;;FA;;;OW)", true),
            ("D:P(A;;FR;;;WD)(A;OICIIO;FA;;;AU)", true),
            ("D:P(A;;FR;;;WD)(A;;0x1301bf;;;AU)", false),
            // Only to write attributes is enough for that.
            ("D:P(A;;FR;;;WD)(A;;0x100;;;BU)", false),
            ("D:P(A;;FA;;;WD)", false),
        ] {
            set_rules(&folder, rules).unwrap();
            let link = itself(&folder);
            assert_eq!(may_follow(&link, true).unwrap(), closed, "{rules}");
            assert!(may_follow(&link, false).unwrap(), "{rules}");
        }
    }

    /// What a restore into a folder that was there already needs to know, and what the access file
    /// needs: who besides the system, the administrators and this user may change and read.
    #[test]
    fn a_folder_says_who_besides_the_trusted_may_change_and_read_it() {
        let dir = TempDir::new("real-exposure");
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        // (rules, others change a folder, others change a file, others read)
        for (rules, folder_open, file_open, read) in [
            (
                "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)",
                false,
                false,
                false,
            ),
            // Handed on to what is made in the folder later: not a change of the folder itself, but
            // what a restore makes there gets it.
            (
                "D:P(A;;FA;;;SY)(A;;FA;;;OW)(A;OICIIO;FA;;;AU)",
                true,
                false,
                false,
            ),
            (
                "D:P(A;;FA;;;SY)(A;;FA;;;OW)(A;CIIO;FA;;;AU)",
                true,
                false,
                false,
            ),
            // Whoever makes it, which is the agent's user.
            (
                "D:P(A;;FA;;;SY)(A;;FA;;;OW)(A;OICIIO;FA;;;CO)",
                false,
                false,
                false,
            ),
            // Everybody may look and read.
            ("D:P(A;;FA;;;OW)(A;;FR;;;WD)", false, false, true),
            ("D:P(A;;FA;;;OW)(A;;0x1301bf;;;AU)", true, true, true),
            // Deleting what lies in it is a change of the folder and not of a file.
            ("D:P(A;;FA;;;OW)(A;;0x40;;;BU)", true, false, false),
            ("D:P(A;;FA;;;OW)(A;;0x100;;;BU)", true, true, false),
            ("D:P(A;;FA;;;WD)", true, true, true),
        ] {
            set_rules(&folder, rules).unwrap();
            let held = itself(&folder);
            let ask = |folder| exposure(&held, folder).unwrap();
            assert_eq!(ask(true).others_change, folder_open, "{rules}");
            assert_eq!(ask(false).others_change, file_open, "{rules}");
            assert_eq!(ask(true).others_read, read, "{rules}");
            assert!(!ask(true).owner_is_other, "{rules}");
            let seen = exposure_at(&folder, true).unwrap().unwrap();
            assert_eq!(seen, ask(true), "{rules}");
        }
    }

    #[test]
    fn what_is_a_link_is_not_asked_who_may_change_it() {
        let dir = TempDir::new("real-exposure-link");
        let link = dir.path().join("link");
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(&link), &plain(dir.path())])
            .output()
            .unwrap();
        assert!(made.status.success());
        assert_eq!(exposure_at(&link, true).unwrap(), None);
        assert!(exposure_at(dir.path(), true).unwrap().is_some());
    }

    /// Calls `work` on a thread of its own, which has given up the privilege to restore files. The
    /// other tests of this process keep it.
    fn without_restore_privilege<T: Send>(work: impl FnOnce() -> T + Send) -> T {
        use windows_sys::Win32::Security::{
            AdjustTokenPrivileges, ImpersonateSelf, LookupPrivilegeValueW, SecurityImpersonation,
            LUID_AND_ATTRIBUTES, SE_PRIVILEGE_REMOVED, SE_RESTORE_NAME, TOKEN_ADJUST_PRIVILEGES,
            TOKEN_PRIVILEGES,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

        let give_up = || {
            // SAFETY: gives this thread a copy of the token of the process.
            assert_ne!(unsafe { ImpersonateSelf(SecurityImpersonation) }, 0);
            let mut token = ptr::null_mut();
            // SAFETY: the pseudo handle needs no closing, and `token` outlives the call.
            let opened = unsafe {
                OpenThreadToken(
                    GetCurrentThread(),
                    TOKEN_ADJUST_PRIVILEGES,
                    1,
                    &raw mut token,
                )
            };
            assert_ne!(opened, 0);
            // SAFETY: the handle is new and owned by nobody else.
            let token = unsafe { OwnedHandle::from_raw_handle(token) };
            let mut wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Attributes: SE_PRIVILEGE_REMOVED,
                    ..Default::default()
                }],
            };
            // SAFETY: the name ends with a zero, and the place for the number outlives the call.
            let found = unsafe {
                LookupPrivilegeValueW(
                    ptr::null(),
                    SE_RESTORE_NAME,
                    &raw mut wanted.Privileges[0].Luid,
                )
            };
            assert_ne!(found, 0);
            // SAFETY: the token is open for this, and the structure holds the one entry it names.
            // It also succeeds where the token never had the privilege.
            let removed = unsafe {
                AdjustTokenPrivileges(
                    token.as_raw_handle(),
                    0,
                    &raw const wanted,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            assert_ne!(removed, 0);
        };
        std::thread::scope(|scope| {
            let thread = scope.spawn(|| {
                give_up();
                work()
            });
            thread.join().unwrap()
        })
    }

    /// What the backup relies on: nobody can give a file of somebody else a second name in a folder
    /// of their own, because a name needs the right to write the file's attributes. Only the
    /// privilege to restore files goes past that, and whoever holds it may write every file anyway.
    #[test]
    fn a_file_whose_attributes_somebody_may_not_write_gets_no_second_name_from_them() {
        let dir = TempDir::new("real-names-denied");
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        std::fs::write(&one, "secret").unwrap();
        let denied = std::process::Command::new("icacls")
            .arg(&one)
            .args(["/deny", "*S-1-1-0:(WA)"])
            .output()
            .unwrap();
        assert!(denied.status.success());
        // An administrator may hold it, and Git Bash switches it on for whatever it starts: so it
        // is on the CI runner.
        let error = without_restore_privilege(|| std::fs::hard_link(&one, &two)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error:?}");
        let allowed = std::process::Command::new("icacls")
            .arg(&one)
            .args(["/remove:d", "*S-1-1-0"])
            .output()
            .unwrap();
        assert!(allowed.status.success());
        std::fs::hard_link(&one, &two).unwrap();
    }

    #[test]
    fn the_names_of_a_file_are_counted() {
        let dir = TempDir::new("real-names");
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        std::fs::write(&one, "").unwrap();
        assert_eq!(names_of(&itself(&one)).unwrap(), 1);
        std::fs::hard_link(&one, &two).unwrap();
        assert_eq!(names_of(&itself(&one)).unwrap(), 2);
        assert_eq!(names_of(&itself(&two)).unwrap(), 2);
    }

    #[test]
    fn links_of_the_system_itself_are_followed() {
        for path in [r"C:\Users\All Users", r"C:\Documents and Settings"] {
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                assert!(meta.is_symlink());
                assert!(may_follow(&itself(path.as_ref()), true).unwrap(), "{path}");
            }
        }
    }

    #[test]
    fn a_handle_says_where_its_link_leads() {
        let dir = TempDir::new("real-target");
        let link = dir.path().join("link");
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(&link), &plain(dir.path())])
            .output()
            .unwrap();
        assert!(made.status.success());
        let mut links = vec![link.clone()];
        links.extend(
            [r"C:\Users\All Users", r"C:\Documents and Settings"]
                .map(PathBuf::from)
                .into_iter()
                .filter(|path| path.symlink_metadata().is_ok()),
        );
        // Needs a right that not everybody has.
        let relative = dir.path().join("relative");
        if std::os::windows::fs::symlink_dir(r"..\other", &relative).is_ok() {
            links.push(relative);
        }
        for path in links {
            let target = link_target(&itself(&path)).unwrap();
            assert_eq!(target, std::fs::read_link(&path).unwrap());
        }
        link_target(&itself(dir.path())).unwrap_err();
        assert!(target_in(&[]).is_none());
        let target = |text: &str| {
            let name: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
            data.extend([0; 6]);
            data.extend(u16::try_from(name.len()).unwrap().to_le_bytes());
            data.extend([0; 4]);
            data.extend(name);
            target_in(&data).unwrap()
        };
        for (kernel, path) in [
            (r"\??\C:\a", r"C:\a"),
            (r"\??\UNC\server\share\a", r"\\server\share\a"),
            (r"\??\Volume{1}\", r"\\?\Volume{1}\"),
            (r"..\a", r"..\a"),
            ("", ""),
        ] {
            assert_eq!(target(kernel), Path::new(path));
        }
        // A target that begins or ends behind the end.
        let mut data = IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes().to_vec();
        data.extend([0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]);
        assert!(target_in(&data).is_none());
    }
}
