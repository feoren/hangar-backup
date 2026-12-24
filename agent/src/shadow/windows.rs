//! The Volume Shadow Copy Service, as far as a backup of files needs it: one shadow copy of a few
//! volumes, no writers (`VSS_CTX_FILE_SHARE_BACKUP`), so it is not persistent and the system deletes
//! it when the last reference is released or the program ends.
//!
//! The `windows-sys` crate has no binding for `IVssBackupComponents` and the factory that makes it
//! is no import of the service's library, so the few calls used here are bound by hand. The order of
//! the methods follows the header `vsbackup.h` (the table of the `winapi` crate has the same).
//!
//! A shadow copy is crash consistent, not application consistent: a database is read as it would
//! be after a power failure.

use std::fs::{File, OpenOptions};
use std::io;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx, GetVolumeNameForVolumeMountPointW,
    GetVolumePathNameW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_STANDARD_INFO,
    SECURITY_IDENTIFICATION,
};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use crate::read::{Failure, Open};
use crate::real::real_path_nt;
use crate::within::Within;

/// `VSS_CTX_FILE_SHARE_BACKUP`: no writers, not persistent, released with the requester.
const CONTEXT_FILE_SHARE_BACKUP: i32 = 0x10;
/// `VSS_OBJECT_SNAPSHOT_SET`.
const OBJECT_SNAPSHOT_SET: i32 = 2;
const ASYNC_FINISHED: HRESULT = 0x0004_230A;
const ASYNC_PENDING: HRESULT = 0x0004_2309;
const E_ACCESSDENIED: u32 = 0x8007_0005;
const RPC_E_CHANGED_MODE: u32 = 0x8001_0106;
const VOLUME_NOT_SUPPORTED: u32 = 0x8004_230C;
const VOLUME_NOT_SUPPORTED_BY_PROVIDER: u32 = 0x8004_230E;
/// Creating one takes seconds, on a busy disk more; a service that stays silent for this long is
/// stuck.
const CREATE_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long the service is waited for at a time, so that a stop of the run is heard.
const CREATE_STEP_MS: u32 = 1000;
/// How often a set is tried, and how long to wait between two tries.
const ATTEMPTS: u32 = 3;
const RETRY_PAUSE: Duration = Duration::from_secs(10);
/// `VSS_E_SNAPSHOT_SET_IN_PROGRESS`.
const SET_IN_PROGRESS: u32 = 0x8004_2316;
const NULL_GUID: GUID = GUID {
    data1: 0,
    data2: 0,
    data3: 0,
    data4: [0; 8],
};
/// What the device names of a shadow copy begin with in the form that every program can open.
const GLOBAL_ROOT: &str = r"\\?\GLOBALROOT";

#[derive(Debug, thiserror::Error)]
pub enum ShadowError {
    #[error("the shadow copy service is not available on this system")]
    NoService,
    #[error("the agent needs administrator or system rights to make shadow copies")]
    AccessDenied,
    #[error("none of the volumes of the job can have a shadow copy")]
    NoVolume,
    #[error("the volume of this file has no shadow copy")]
    NotCovered,
    #[error("the shadow copy service did not finish in time")]
    Timeout,
    #[error("the run was stopped")]
    Stopped,
    #[error("the shadow copy service refused (code {0:#010x})")]
    Refused(u32),
    #[error("the shadow copy has a device name that cannot be used")]
    Device,
}

impl ShadowError {
    fn of(code: HRESULT) -> Self {
        match code.cast_unsigned() {
            E_ACCESSDENIED => Self::AccessDenied,
            other => Self::Refused(other),
        }
    }
}

fn check(code: HRESULT) -> Result<(), ShadowError> {
    match code {
        0.. => Ok(()),
        failed => Err(ShadowError::of(failed)),
    }
}

#[repr(C)]
struct Components {
    vtable: *const ComponentsVtable,
}

/// `IVssBackupComponents`; the slots that are not used are only there to keep the others where they
/// are.
#[repr(C)]
struct ComponentsVtable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut Components) -> u32,
    // GetWriterComponentsCount, GetWriterComponents.
    _writer_components: [usize; 2],
    initialize_for_backup: unsafe extern "system" fn(*mut Components, *const u16) -> HRESULT,
    // SetBackupState up to PostRestore.
    _backup_and_restore: [usize; 29],
    set_context: unsafe extern "system" fn(*mut Components, i32) -> HRESULT,
    start_snapshot_set: unsafe extern "system" fn(*mut Components, *mut GUID) -> HRESULT,
    add_to_snapshot_set:
        unsafe extern "system" fn(*mut Components, *const u16, GUID, *mut GUID) -> HRESULT,
    do_snapshot_set: unsafe extern "system" fn(*mut Components, *mut *mut Async) -> HRESULT,
    delete_snapshots:
        unsafe extern "system" fn(*mut Components, GUID, i32, i32, *mut i32, *mut GUID) -> HRESULT,
    // ImportSnapshots, BreakSnapshotSet.
    _import_and_break: [usize; 2],
    get_snapshot_properties:
        unsafe extern "system" fn(*mut Components, GUID, *mut SnapshotProp) -> HRESULT,
}

#[repr(C)]
struct Async {
    vtable: *const AsyncVtable,
}

/// `IVssAsync`.
#[repr(C)]
struct AsyncVtable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut Async) -> u32,
    cancel: unsafe extern "system" fn(*mut Async) -> HRESULT,
    wait: unsafe extern "system" fn(*mut Async, u32) -> HRESULT,
    query_status: unsafe extern "system" fn(*mut Async, *mut HRESULT, *mut i32) -> HRESULT,
}

/// `VSS_SNAPSHOT_PROP`.
#[repr(C)]
struct SnapshotProp {
    snapshot_id: GUID,
    snapshot_set_id: GUID,
    snapshots_count: i32,
    device_object: *mut u16,
    original_volume_name: *mut u16,
    originating_machine: *mut u16,
    service_machine: *mut u16,
    exposed_name: *mut u16,
    exposed_path: *mut u16,
    provider_id: GUID,
    attributes: i32,
    created: i64,
    status: i32,
}

type CreateComponents = unsafe extern "system" fn(*mut *mut Components) -> HRESULT;
type FreeProperties = unsafe extern "system" fn(*mut SnapshotProp);

/// What the service's library exports under internal names.
struct Api {
    create: CreateComponents,
    free_properties: FreeProperties,
}

fn api() -> Result<&'static Api, ShadowError> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref().ok_or(ShadowError::NoService)
}

fn load() -> Option<Api> {
    let name = wide(Path::new("vssapi.dll"));
    // SAFETY: the name ends with a zero. Only the system folder is searched, so no library of the
    // same name next to the program or in the working folder is loaded. The library stays loaded
    // for as long as the program runs.
    let module =
        unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return None;
    }
    // SAFETY: the module is loaded and the name is a string with a zero at its end.
    let create =
        unsafe { GetProcAddress(module, c"CreateVssBackupComponentsInternal".as_ptr().cast()) }?;
    // SAFETY: as above.
    let free =
        unsafe { GetProcAddress(module, c"VssFreeSnapshotPropertiesInternal".as_ptr().cast()) }?;
    // SAFETY: both are functions with these signatures, as `CreateVssBackupComponents` and
    // `VssFreeSnapshotProperties` of `vsbackup.h` are defined as calls to them.
    unsafe {
        Some(Api {
            create: std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateComponents>(
                create,
            ),
            free_properties: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                FreeProperties,
            >(free),
        })
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn from_wide(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// Where the volume of `path` is mounted (`C:\`, or a folder of another volume), as the system
/// writes it.
fn volume_root(path: &Path) -> io::Result<String> {
    let path = wide(path);
    let mut root = vec![0_u16; 1024];
    // SAFETY: the path ends with a zero, and the call writes at most as many units into `root` as
    // it is long.
    let found = unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if found == 0 {
        return Err(io::Error::last_os_error());
    }
    let root = from_wide(&root);
    Ok(root.strip_prefix(r"\\?\").unwrap_or(&root).to_owned())
}

/// The name of the volume that is mounted at `root`, which is what a shadow copy is asked for.
fn volume_name(root: &str) -> io::Result<String> {
    let root = wide(Path::new(root));
    let mut name = vec![0_u16; 64];
    // SAFETY: the root ends with a zero, and the call writes at most as many units into `name` as
    // it is long.
    let found = unsafe {
        GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
    };
    if found == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(from_wide(&name))
}

struct Volume {
    /// Lower case, with a backslash at the end.
    root: String,
    /// `\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopyN`.
    device: String,
}

/// One shadow copy of one or more volumes, released when this is dropped.
///
/// Not `Send`, on purpose (the raw pointer): COM is started on the thread that makes it and ended
/// on the same one when it is dropped, and the interface belongs to that apartment. Nobody may add
/// `unsafe impl Send` to it.
pub struct Snapshot {
    components: *mut Components,
    set: Option<GUID>,
    volumes: Vec<Volume>,
    com: bool,
}

impl Snapshot {
    /// Of the volumes the `roots` lie on. A volume that cannot have one is left out, and its files
    /// are reported when one is asked for.
    fn create(roots: &[PathBuf], halted: &dyn Fn() -> bool) -> Result<Self, ShadowError> {
        let api = api()?;
        let mut wanted: Vec<(String, String)> = Vec::new();
        for root in roots {
            // A share, a root that is gone: nothing for a shadow copy; its path says so itself.
            let Ok(mount) = volume_root(root) else {
                continue;
            };
            let Ok(name) = volume_name(&mount) else {
                continue;
            };
            if !wanted.iter().any(|(_, known)| *known == name) {
                wanted.push((mount, name));
            }
        }
        if wanted.is_empty() {
            return Err(ShadowError::NoVolume);
        }
        Self::try_set(api, &wanted, halted)
    }

    /// One set of exactly these volumes (`\\?\Volume{...}\`), for the image of a disk, with the
    /// device of each in the same order. A volume that cannot have a shadow copy fails the set.
    pub fn of_volumes(
        names: &[String],
        halted: &dyn Fn() -> bool,
    ) -> Result<(Self, Vec<String>), ShadowError> {
        let api = api()?;
        // The name stands where the files' walk keeps the mount point.
        let wanted: Vec<(String, String)> = names
            .iter()
            .map(|name| (name.clone(), name.clone()))
            .collect();
        if wanted.is_empty() {
            return Err(ShadowError::NoVolume);
        }
        let snapshot = Self::try_set(api, &wanted, halted)?;
        let devices = names
            .iter()
            .map(|name| {
                let name = name.to_lowercase();
                let volume = snapshot.volumes.iter().find(|volume| volume.root == name);
                volume.map(|volume| volume.device.clone())
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(ShadowError::NoVolume)?;
        Ok((snapshot, devices))
    }

    fn try_set(
        api: &Api,
        wanted: &[(String, String)],
        halted: &dyn Fn() -> bool,
    ) -> Result<Self, ShadowError> {
        // The service makes one set at a time, for the whole system. When another program is at it
        // (a backup, a second run) the set is dropped and made again after a pause.
        let deadline = Instant::now() + CREATE_LIMIT;
        let mut attempt = 1;
        loop {
            match Self::make(api, wanted, halted, deadline) {
                Err(error) if attempt < ATTEMPTS && retry(&error) => {
                    pause(halted, deadline)?;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// One try at the whole set.
    fn make(
        api: &Api,
        wanted: &[(String, String)],
        halted: &dyn Fn() -> bool,
        deadline: Instant,
    ) -> Result<Self, ShadowError> {
        let mut snapshot = Self {
            components: ptr::null_mut(),
            set: None,
            volumes: Vec::new(),
            com: false,
        };
        // SAFETY: no pointer is passed; every success is balanced in `Drop`.
        let started = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) };
        match started.cast_unsigned() {
            // A thread that is a single-threaded apartment already stays one.
            RPC_E_CHANGED_MODE => {}
            _ => {
                check(started)?;
                snapshot.com = true;
            }
        }
        // SAFETY: the factory only writes the interface pointer it returns.
        check(unsafe { (api.create)(&raw mut snapshot.components) })?;
        if snapshot.components.is_null() {
            return Err(ShadowError::NoService);
        }
        // SAFETY: `components` is a live interface (above) and the table is that of its type.
        let vtable = unsafe { &*(*snapshot.components).vtable };
        let this = snapshot.components;
        // SAFETY: a null XML is what asks for the defaults.
        check(unsafe { (vtable.initialize_for_backup)(this, ptr::null()) })?;
        // SAFETY: only a number is passed. The context comes before anything else is asked.
        check(unsafe { (vtable.set_context)(this, CONTEXT_FILE_SHARE_BACKUP) })?;
        let mut set = NULL_GUID;
        // SAFETY: `set` is where the id of the set is written.
        check(unsafe { (vtable.start_snapshot_set)(this, &raw mut set) })?;
        snapshot.set = Some(set);
        let mut added = Vec::new();
        for (mount, name) in wanted {
            let volume = wide(Path::new(name));
            let mut id = NULL_GUID;
            // SAFETY: the name ends with a zero and `id` is where the id of the snapshot is written.
            let code = unsafe {
                (vtable.add_to_snapshot_set)(this, volume.as_ptr(), NULL_GUID, &raw mut id)
            };
            match code.cast_unsigned() {
                VOLUME_NOT_SUPPORTED | VOLUME_NOT_SUPPORTED_BY_PROVIDER => continue,
                _ => check(code)?,
            }
            added.push((mount.clone(), id));
        }
        if added.is_empty() {
            return Err(ShadowError::NoVolume);
        }
        let mut pending: *mut Async = ptr::null_mut();
        // SAFETY: `pending` is where the interface for waiting is written.
        check(unsafe { (vtable.do_snapshot_set)(this, &raw mut pending) })?;
        wait(pending, halted, deadline)?;
        for (mount, id) in added {
            let device = snapshot.device_of(api, id)?;
            snapshot.volumes.push(Volume {
                root: mount.to_lowercase(),
                device,
            });
        }
        Ok(snapshot)
    }

    fn device_of(&self, api: &Api, id: GUID) -> Result<String, ShadowError> {
        // SAFETY: `components` is a live interface here.
        let vtable = unsafe { &*(*self.components).vtable };
        // SAFETY: all fields are numbers, pointers and ids; a zero is a value of each.
        let mut props: SnapshotProp = unsafe { std::mem::zeroed() };
        // SAFETY: `props` is where the properties are written.
        check(unsafe { (vtable.get_snapshot_properties)(self.components, id, &raw mut props) })?;
        let device = if props.device_object.is_null() {
            None
        } else {
            let mut length = 0;
            // SAFETY: the service gives a string with a zero at its end, which it keeps until the
            // properties are freed, right after this; the loop stops at that zero.
            while unsafe { *props.device_object.add(length) } != 0 {
                length += 1;
            }
            // SAFETY: the `length` units before the zero were just read.
            Some(from_wide(unsafe {
                std::slice::from_raw_parts(props.device_object, length)
            }))
        };
        // SAFETY: the properties were filled by the service and are freed once.
        unsafe { (api.free_properties)(&raw mut props) };
        device
            .filter(|device| {
                device
                    .get(..GLOBAL_ROOT.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(GLOBAL_ROOT))
                    && !device.ends_with('\\')
            })
            .ok_or(ShadowError::Device)
    }

    /// Where the file at `real`, as the system names it now (every link on the way resolved, no
    /// short names), is in the shadow copy: the folder the volume's copy is opened from, the names
    /// below it, and the name the system must give the opened file for it to be the one meant.
    fn locate(&self, real: &Path) -> Result<Located, ShadowError> {
        let text = real.to_str().ok_or(ShadowError::NotCovered)?;
        let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
        if plain.starts_with(r"UNC\") {
            return Err(ShadowError::NotCovered);
        }
        // The volume this very file lies on, which may be another one than that of the path of the job:
        // the folder `C:\mnt\data` can be a volume of its own.
        let root = volume_root(real)
            .map_err(|_| ShadowError::NotCovered)?
            .to_lowercase();
        let volume = self.volumes.iter().find(|volume| volume.root == root);
        let volume = volume.ok_or(ShadowError::NotCovered)?;
        let lower = plain.to_lowercase();
        // Lower and upper case may differ in length in a few languages; then it is not the same path.
        let rest = match (lower.len() == plain.len(), lower.strip_prefix(&root)) {
            (true, Some(rest)) if !rest.is_empty() => plain.get(root.len()..),
            _ => None,
        };
        let rest = rest.ok_or(ShadowError::NotCovered)?;
        let nt = volume
            .device
            .get(GLOBAL_ROOT.len()..)
            .ok_or(ShadowError::Device)?;
        Ok(Located {
            base: PathBuf::from(&volume.device),
            rest: rest.to_owned(),
            expected: format!(r"{nt}\{rest}"),
        })
    }
}

struct Located {
    base: PathBuf,
    rest: String,
    expected: String,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if !self.components.is_null() {
            // SAFETY: `components` is a live interface until the release below.
            let vtable = unsafe { &*(*self.components).vtable };
            if let Some(set) = self.set {
                let (mut deleted, mut left) = (0, NULL_GUID);
                // Only the set this run made. There is nothing to do if it fails: it is not
                // persistent and goes with the release, or at the latest with this program.
                // SAFETY: the two outputs are where the count and an id are written.
                let _ = unsafe {
                    (vtable.delete_snapshots)(
                        self.components,
                        set,
                        OBJECT_SNAPSHOT_SET,
                        1,
                        &raw mut deleted,
                        &raw mut left,
                    )
                };
            }
            // SAFETY: the one reference this holds, released once.
            unsafe { (vtable.release)(self.components) };
        }
        if self.com {
            // SAFETY: balances the call that succeeded on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Whether another try can make it: the service was busy with a set of somebody else.
fn retry(error: &ShadowError) -> bool {
    matches!(error, ShadowError::Refused(SET_IN_PROGRESS))
}

/// Waits `RETRY_PAUSE` before the next try, and hears a stop of the run every second. What is
/// spent counts against the same limit as the creation itself.
fn pause(halted: &dyn Fn() -> bool, deadline: Instant) -> Result<(), ShadowError> {
    let until = Instant::now() + RETRY_PAUSE;
    while Instant::now() < until {
        if halted() {
            return Err(ShadowError::Stopped);
        }
        if Instant::now() >= deadline {
            return Err(ShadowError::Timeout);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

/// Waits for an asynchronous call and releases it. Looks again every second, so a stop of the run
/// is heard; whatever ends the wait before the service is done cancels the call.
fn wait(
    pending: *mut Async,
    halted: &dyn Fn() -> bool,
    deadline: Instant,
) -> Result<(), ShadowError> {
    if pending.is_null() {
        return Err(ShadowError::NoService);
    }
    // SAFETY: `pending` is a live interface the service has returned, released at the end.
    let vtable = unsafe { &*(*pending).vtable };
    let result = loop {
        // SAFETY: `pending` is live; only a number is passed.
        let waited = check(unsafe { (vtable.wait)(pending, CREATE_STEP_MS) });
        let (mut status, mut reserved) = (0, 0);
        // SAFETY: `pending` is live; the two outputs are where a status and a reserved number go.
        let asked =
            check(unsafe { (vtable.query_status)(pending, &raw mut status, &raw mut reserved) });
        match (waited.and(asked), status) {
            (Err(error), _) => break Err(error),
            (Ok(()), ASYNC_FINISHED) => break Ok(()),
            (Ok(()), ASYNC_PENDING) => {
                if halted() {
                    break Err(ShadowError::Stopped);
                }
                if Instant::now() >= deadline {
                    break Err(ShadowError::Timeout);
                }
            }
            (Ok(()), failed) => break Err(ShadowError::of(failed)),
        }
    };
    if result.is_err() {
        // Nothing to do if it fails; it may as well be done already.
        // SAFETY: `pending` is live until the release below.
        let _ = unsafe { (vtable.cancel)(pending) };
    }
    // SAFETY: the one reference this holds, released once.
    unsafe { (vtable.release)(pending) };
    result
}

/// What tells a file from another one, and from one with more or fewer names.
#[derive(Debug, PartialEq, Eq)]
struct Identity {
    id: [u8; 16],
    links: u32,
}

fn identity(file: &File) -> io::Result<Identity> {
    // SAFETY: all fields are numbers; a zero is a value of each.
    let mut id: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for as long as `file` lives, and `id` is the structure that
    // `FileIdInfo` names, given with its size.
    let got = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if got == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: all fields are numbers and flags; a zero is a value of each.
    let mut standard: FILE_STANDARD_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: as above, with `FileStandardInfo`.
    let got = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&raw mut standard).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if got == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Identity {
        id: id.FileId.Identifier,
        links: standard.NumberOfLinks,
    })
}

/// A name that is not there in the shadow copy was made after it.
fn missing(error: io::Error) -> Failure {
    match error.kind() {
        io::ErrorKind::NotFound => Failure::NotInShadow,
        _ => error.into(),
    }
}

/// Opens `rest`, names joined by backslashes, below `base`, and fails for a link anywhere on the way
/// or at its end. The shadow copy is frozen, so looking at each name before it is passed cannot
/// race with anybody. A link there would be followed with the rights of the agent, to a named pipe
/// or a share, before any check of where the file ended up could happen.
fn open_below(base: &Path, rest: &str) -> Result<File, Failure> {
    let is_link = |file: &File| -> Result<bool, Failure> {
        Ok(file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    };
    let mut at = base.to_owned();
    let mut names = rest.split('\\').peekable();
    while let Some(name) = names.next() {
        if name.is_empty() || name == "." || name == ".." || name.contains([':', '/']) {
            return Err(Failure::Swapped);
        }
        at.push(name);
        if names.peek().is_some() {
            let folder = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&at)
                .map_err(missing)?;
            if is_link(&folder)? {
                return Err(Failure::Swapped);
            }
        }
    }
    // Should it be somebody's pipe, they must not act in the name of the agent.
    let file = OpenOptions::new()
        .read(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&at)
        .map_err(missing)?;
    match is_link(&file)? {
        true => Err(Failure::Swapped),
        false => Ok(file),
    }
}

/// Opens one file from the shadow copy.
struct Opener<'a> {
    /// Keeps the shadow copy alive for as long as a file is opened from it.
    _snapshot: PhantomData<&'a Snapshot>,
    /// The file as the walk knows it, which is the only one this opens.
    original: PathBuf,
    /// The same file on the disk now, opened for its attributes only: it is what the copy's file has
    /// to be.
    live: File,
    base: PathBuf,
    rest: String,
    expected: String,
}

impl Open for Opener<'_> {
    fn open(&self, path: &Path) -> Result<File, Failure> {
        if path != self.original {
            return Err(Failure::Swapped);
        }
        let file = open_below(&self.base, &self.rest)?;
        // What was opened must be the file that was meant, also where the copy has other names.
        let real = real_path_nt(&file)?;
        let real = real.to_string_lossy();
        let real = real.strip_prefix(GLOBAL_ROOT).unwrap_or(&real);
        if real.to_lowercase() != self.expected.to_lowercase() {
            return Err(Failure::Swapped);
        }
        // A name that was a link to somebody else's file when the copy was made would read that
        // file's contents under this name.
        if identity(&self.live)? == identity(&file)? {
            Ok(file)
        } else {
            Err(Failure::NotTheSame)
        }
    }
}

/// A reason of the walk's own warnings (`Cannot be read: access denied.`) as the part of another
/// sentence: no prefix, no capital, no full stop.
fn brief(reason: &str) -> String {
    let reason = reason.strip_prefix("Cannot be read: ").unwrap_or(reason);
    let reason = reason.trim_end_matches('.');
    let mut letters = reason.chars();
    match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// A shadow copy that is made when it is first needed, once for the whole run.
pub struct Shadow {
    roots: Vec<PathBuf>,
    state: State,
}

enum State {
    Idle,
    Ready(Snapshot),
    /// Why there is none; every file that needs one hears it.
    Failed(String),
}

impl Shadow {
    /// `roots`: the paths of the job in the protocol's form.
    pub fn new(roots: &[String]) -> Self {
        Self {
            roots: roots
                .iter()
                .map(|root| crate::paths::to_system(root))
                .collect(),
            state: State::Idle,
        }
    }

    /// A way to open `path` from the shadow copy, or the reason there is none.
    pub fn opener(
        &mut self,
        within: &Within,
        path: &Path,
        halted: &dyn Fn() -> bool,
    ) -> Result<Box<dyn Open + '_>, String> {
        // First, and before any shadow copy is made for it: where the file is, as the walk's own
        // checks see it. A folder that was exchanged for a link since the walk looked leads
        // elsewhere, and a service that reads with the agent's rights must not follow.
        let (live, real) = match within.real(path) {
            Ok(found) => found,
            Err(failure) => return Err(brief(&failure.said().message)),
        };
        if matches!(self.state, State::Idle) {
            self.state = match Snapshot::create(&self.roots, halted) {
                Ok(snapshot) => State::Ready(snapshot),
                Err(error) => State::Failed(error.to_string()),
            };
        }
        let snapshot = match &self.state {
            State::Ready(snapshot) => snapshot,
            State::Failed(reason) => return Err(reason.clone()),
            State::Idle => return Err(ShadowError::NoService.to_string()),
        };
        let located = snapshot.locate(&real).map_err(|error| error.to_string())?;
        Ok(Box::new(Opener {
            _snapshot: PhantomData,
            original: path.to_owned(),
            live,
            base: located.base,
            rest: located.rest,
            expected: located.expected,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Read as _;
    use std::time::Duration;

    use super::*;
    use crate::real::real_path;
    use crate::testutil::{vss_lock, vss_required, TempDir};

    /// Not every machine that runs the tests may make a shadow copy. Where it must be possible
    /// (the CI runner, which is an administrator), `HANGAR_REQUIRE_VSS` makes a miss a failure.
    fn skip_unless_required(error: &ShadowError) {
        assert!(!vss_required(), "a shadow copy is required here: {error}");
        eprintln!("SKIPPED, no shadow copy possible here: {error}");
    }

    #[test]
    fn only_a_busy_service_is_tried_again() {
        assert!(retry(&ShadowError::Refused(SET_IN_PROGRESS)));
        for error in [
            ShadowError::AccessDenied,
            ShadowError::Refused(0x8004_2317),
            ShadowError::Refused(VOLUME_NOT_SUPPORTED),
            ShadowError::NoService,
            ShadowError::NoVolume,
            ShadowError::Timeout,
            ShadowError::Stopped,
        ] {
            assert!(!retry(&error), "{error}");
        }
        assert!(matches!(
            ShadowError::of(SET_IN_PROGRESS as i32),
            ShadowError::Refused(SET_IN_PROGRESS)
        ));
    }

    #[test]
    fn a_pause_between_tries_hears_a_stop_and_the_limit() {
        let soon = Instant::now() + Duration::from_secs(60);
        assert!(matches!(pause(&|| true, soon), Err(ShadowError::Stopped)));
        let past = Instant::now();
        assert!(matches!(pause(&|| false, past), Err(ShadowError::Timeout)));
    }

    #[test]
    fn a_reason_fits_into_another_sentence() {
        assert_eq!(brief("Cannot be read: access denied."), "access denied");
        assert_eq!(
            brief(&Failure::Swapped.said().message),
            "replaced by something else while it was opened"
        );
        assert_eq!(brief(""), "");
    }

    /// A snapshot that holds no service, for what only needs the names.
    fn named(root: &str, device: &str) -> Snapshot {
        Snapshot {
            components: ptr::null_mut(),
            set: None,
            volumes: vec![Volume {
                root: root.to_lowercase(),
                device: device.to_owned(),
            }],
            com: false,
        }
    }

    /// The file as the walk opens it live, for its attributes only.
    fn live_handle(path: &Path) -> File {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .unwrap()
    }

    /// Somebody puts a link in place of a folder after the walk has looked at it, and waits for
    /// the service, which reads what the agent's rights allow, to read a locked file elsewhere.
    #[test]
    fn a_locked_file_behind_an_exchanged_folder_is_not_taken_from_a_shadow_copy() {
        let dir = TempDir::new("shadow-exchange");
        let (root, secret) = (dir.path().join("job"), dir.path().join("secret"));
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&secret).unwrap();
        fs::write(root.join("sub/file"), b"own").unwrap();
        fs::write(secret.join("file"), b"secret").unwrap();
        let within = Within::new(&root).ok().unwrap();
        let file = root.join("sub/file");
        fs::rename(root.join("sub"), root.join("sub.old")).unwrap();
        junction(&root.join("sub"), &secret);
        assert_eq!(fs::read(&file).unwrap(), b"secret", "the attack works");
        let mut shadow = Shadow::new(&[crate::paths::to_protocol(&root).unwrap()]);
        let reason = shadow.opener(&within, &file, &|| false).err().unwrap();
        assert_eq!(reason, brief(&Failure::Swapped.said().message));
        fs::remove_dir(root.join("sub")).unwrap();
    }

    #[test]
    fn a_volume_has_a_root_and_a_name() {
        let dir = TempDir::new("shadow-volume");
        let root = volume_root(dir.path()).unwrap();
        assert!(root.ends_with('\\') && !root.starts_with(r"\\?\"), "{root}");
        assert!(dir
            .path()
            .to_str()
            .unwrap()
            .to_lowercase()
            .contains(&root.to_lowercase()[..2]));
        let name = volume_name(&root).unwrap();
        assert!(
            name.starts_with(r"\\?\Volume{") && name.ends_with('\\'),
            "{name}"
        );
    }

    #[test]
    fn a_path_is_found_in_the_copy_of_its_own_volume_only() {
        let dir = TempDir::new("shadow-locate");
        let file = dir.path().join("a b.txt");
        fs::write(&file, b"x").unwrap();
        let root = volume_root(&file).unwrap();
        let device = r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy7";
        let snapshot = named(&root, device);
        let located = snapshot.locate(&file).unwrap();
        let rest = file.to_str().unwrap().trim_start_matches(r"\\?\")[root.len()..].to_owned();
        assert_eq!(located.base, PathBuf::from(device));
        assert_eq!(located.rest, rest);
        assert_eq!(
            located.expected,
            format!(r"\Device\HarddiskVolumeShadowCopy7\{rest}")
        );
        // Another volume, a share, a path that is not text.
        let other = named("zz:\\", device);
        assert!(matches!(other.locate(&file), Err(ShadowError::NotCovered)));
        let share = Path::new(r"\\?\UNC\server\share\file");
        assert!(matches!(
            snapshot.locate(share),
            Err(ShadowError::NotCovered)
        ));
    }

    /// Some letters have a lower case of another length; cutting the path by the length of the
    /// root must not land inside a character.
    #[test]
    fn a_name_whose_lower_case_is_longer_is_no_panic() {
        let dir = TempDir::new("shadow-case");
        let root = volume_root(dir.path()).unwrap();
        let snapshot = named(&root, r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy7");
        let odd = dir.path().join("\u{130}\u{130}\u{130}.txt");
        assert!(matches!(
            snapshot.locate(&odd),
            Err(ShadowError::NotCovered)
        ));
    }

    /// Makes `link` a junction to `target`, as somebody without any rights can.
    fn junction(link: &Path, target: &Path) {
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(link), &plain(target)])
            .output()
            .unwrap();
        assert!(made.status.success());
    }

    #[test]
    fn a_link_in_the_copy_is_not_followed() {
        let dir = TempDir::new("shadow-link");
        let (inside, outside) = (dir.path().join("inside"), dir.path().join("outside"));
        fs::create_dir_all(&inside).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(inside.join("file"), b"in the copy").unwrap();
        fs::write(outside.join("secret"), b"elsewhere").unwrap();
        junction(&inside.join("way"), &outside);
        let mut text = String::new();
        let mut file = open_below(dir.path(), r"inside\file").ok().unwrap();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "in the copy");
        // On the way; and as the last name, where a folder is no file to open anyway.
        assert!(matches!(
            open_below(dir.path(), r"inside\way\secret"),
            Err(Failure::Swapped)
        ));
        assert!(open_below(dir.path(), r"inside\way").is_err());
        // A link to a file, where the system lets the user make one.
        if std::os::windows::fs::symlink_file(outside.join("secret"), inside.join("sym")).is_ok() {
            assert!(matches!(
                open_below(dir.path(), r"inside\sym"),
                Err(Failure::Swapped)
            ));
        }
        for bad in [
            "",
            r"inside\..\outside\secret",
            r"inside\file:stream",
            "inside/file",
        ] {
            assert!(
                matches!(open_below(dir.path(), bad), Err(Failure::Swapped)),
                "{bad}"
            );
        }
        assert!(matches!(
            open_below(dir.path(), r"inside\none"),
            Err(Failure::NotInShadow)
        ));
        fs::remove_dir(inside.join("way")).unwrap();
    }

    #[test]
    fn a_file_is_told_from_another_and_from_a_hard_link() {
        let dir = TempDir::new("shadow-identity");
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        fs::write(&one, b"one").unwrap();
        fs::write(&two, b"two").unwrap();
        let alone = identity(&File::open(&one).unwrap()).unwrap();
        assert_eq!(alone.links, 1);
        assert_ne!(alone, identity(&File::open(&two).unwrap()).unwrap());
        fs::hard_link(&one, dir.path().join("another name")).unwrap();
        let linked = identity(&File::open(&one).unwrap()).unwrap();
        assert_eq!((linked.id, linked.links), (alone.id, 2));
        assert_ne!(linked, alone, "a new name is a change");
    }

    /// Everything the opener does after the shadow copy exists, on a folder that plays it.
    #[test]
    fn only_the_file_that_was_meant_is_opened() {
        let dir = TempDir::new("shadow-opener");
        let (one, other) = (dir.path().join("one"), dir.path().join("other"));
        fs::write(&one, b"one").unwrap();
        fs::write(&other, b"other").unwrap();
        let live = live_handle;
        let nt = |name: &str| {
            let real = real_path_nt(&File::open(dir.path().join(name)).unwrap()).unwrap();
            real.to_string_lossy().into_owned()
        };
        let opener = |original: &Path, live_file: File, rest: &str, expected: String| Opener {
            _snapshot: PhantomData,
            original: original.to_owned(),
            live: live_file,
            base: dir.path().to_owned(),
            rest: rest.to_owned(),
            expected,
        };
        let mut text = String::new();
        let good = opener(&one, live(&one), "one", nt("one"));
        good.open(&one)
            .ok()
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "one");
        // Another path than the one it was made for.
        assert!(matches!(good.open(&other), Err(Failure::Swapped)));
        // The system names the opened file differently than expected.
        let wrong = opener(&one, live(&one), "one", nt("other"));
        assert!(matches!(wrong.open(&one), Err(Failure::Swapped)));
        // The copy has another file under the name than the one on the disk.
        let mixed = opener(&one, live(&other), "one", nt("one"));
        assert!(matches!(mixed.open(&one), Err(Failure::NotTheSame)));
    }

    /// The question the whole thing stands on, with a real shadow copy: a file that is locked
    /// reads from it, with the contents, the name and the times it had, and the copy is gone when
    /// it is released.
    #[test]
    fn a_locked_file_reads_from_a_shadow_copy_and_the_copy_goes_away() {
        let _turn = vss_lock();
        let dir = TempDir::new("shadow-real");
        let file = dir.path().join("locked file ä.txt");
        let content = b"what was in the file when the shadow copy was made";
        fs::write(&file, content).unwrap();
        let old = std::time::UNIX_EPOCH + Duration::new(1_200_000_000, 123_456_700);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let before = fs::metadata(&file).unwrap().modified().unwrap();

        // Nobody else can open it now.
        let holder = OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        assert!(fs::File::open(&file).is_err(), "the file is locked");

        let roots = [dir.path().to_owned()];
        let snapshot = match Snapshot::create(&roots, &|| false) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                skip_unless_required(&error);
                return;
            }
        };
        let real = real_path(&live_handle(&file)).unwrap();
        let located = snapshot.locate(&real).unwrap();
        let shadow = located.base.join(&located.rest);
        let opener = Opener {
            _snapshot: PhantomData,
            original: file.clone(),
            live: live_handle(&file),
            base: located.base,
            rest: located.rest,
            expected: located.expected,
        };
        let mut copy = opener.open(&file).ok().unwrap();
        let mut read = Vec::new();
        copy.read_to_end(&mut read).unwrap();
        assert_eq!(read, content);
        assert_eq!(copy.metadata().unwrap().modified().unwrap(), before);
        drop((copy, holder));
        drop(snapshot);
        let gone = fs::metadata(&shadow);
        assert!(
            gone.is_err(),
            "the shadow copy is released with the snapshot"
        );
    }

    #[test]
    fn without_a_service_the_reason_is_told() {
        let _turn = vss_lock();
        let dir = TempDir::new("shadow-reason");
        let mut shadow = Shadow::new(&[crate::paths::to_protocol(dir.path()).unwrap()]);
        let file = dir.path().join("x");
        fs::write(&file, b"x").unwrap();
        // The machine may be able to make shadow copies; the test above covers that.
        let Some(reason) = shadow
            .opener(&Within::new(dir.path()).ok().unwrap(), &file, &|| false)
            .err()
        else {
            return;
        };
        assert!(!reason.is_empty());
        assert!(
            !reason.contains(dir.path().to_str().unwrap()),
            "no path in it"
        );
        // The second ask answers the same without trying again.
        assert_eq!(
            shadow
                .opener(&Within::new(dir.path()).ok().unwrap(), &file, &|| false)
                .err(),
            Some(reason)
        );
    }
}
