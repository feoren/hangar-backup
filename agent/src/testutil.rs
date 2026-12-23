//! Test folders live in `tests/.tmp/` of the project, never anywhere else.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
#[cfg(windows)]
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The shadow copy service makes one set at a time, for the whole system, so the tests that make
/// one take turns.
#[cfg(windows)]
pub fn vss_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a missing shadow copy is a failure of the test and not a reason to skip it: the CI runner
/// is an administrator and sets this. The variable is empty where it makes no sense.
#[cfg(windows)]
pub fn vss_required() -> bool {
    std::env::var("HANGAR_REQUIRE_VSS").is_ok_and(|value| value == "1")
}

/// What a program of somebody else does that keeps a file back with an oplock, as an editor or
/// a virus scanner may, or somebody who wants the backup to wait.
#[cfg(windows)]
pub mod oplock {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, WAIT_OBJECT_0};
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
    use windows_sys::Win32::System::Ioctl::{
        FSCTL_REQUEST_OPLOCK, OPLOCK_LEVEL_CACHE_HANDLE, OPLOCK_LEVEL_CACHE_READ,
        OPLOCK_LEVEL_CACHE_WRITE, REQUEST_OPLOCK_CURRENT_VERSION, REQUEST_OPLOCK_INPUT_BUFFER,
        REQUEST_OPLOCK_INPUT_FLAG_REQUEST, REQUEST_OPLOCK_OUTPUT_BUFFER,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows_sys::Win32::System::IO::{DeviceIoControl, OVERLAPPED};

    use std::fs::File;
    use std::path::Path;

    /// The strongest oplock a program can ask for on a file it has open alone.
    pub struct Holder {
        // First, so that closing it ends the request before the rest goes.
        file: File,
        _input: Box<REQUEST_OPLOCK_INPUT_BUFFER>,
        _output: Box<REQUEST_OPLOCK_OUTPUT_BUFFER>,
        _overlapped: Box<OVERLAPPED>,
        event: OwnedHandle,
    }

    impl Holder {
        pub fn new(path: &Path) -> Self {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OVERLAPPED)
                .open(path)
                .unwrap();
            // SAFETY: no attributes and no name; the event is made for this alone.
            let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            assert!(!event.is_null());
            // SAFETY: the handle is new and owned by nobody else.
            let event = unsafe { OwnedHandle::from_raw_handle(event) };
            let mut input = Box::new(REQUEST_OPLOCK_INPUT_BUFFER {
                StructureVersion: REQUEST_OPLOCK_CURRENT_VERSION as u16,
                StructureLength: size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u16,
                RequestedOplockLevel: OPLOCK_LEVEL_CACHE_READ
                    | OPLOCK_LEVEL_CACHE_WRITE
                    | OPLOCK_LEVEL_CACHE_HANDLE,
                Flags: REQUEST_OPLOCK_INPUT_FLAG_REQUEST,
            });
            let mut output = Box::new(REQUEST_OPLOCK_OUTPUT_BUFFER::default());
            let mut overlapped = Box::new(OVERLAPPED::default());
            overlapped.hEvent = event.as_raw_handle();
            // SAFETY: the buffers and the structure live in boxes that this value keeps until
            // after the handle is closed, which ends the request.
            let done = unsafe {
                DeviceIoControl(
                    file.as_raw_handle(),
                    FSCTL_REQUEST_OPLOCK,
                    ptr::from_mut(&mut *input).cast::<c_void>(),
                    size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u32,
                    ptr::from_mut(&mut *output).cast::<c_void>(),
                    size_of::<REQUEST_OPLOCK_OUTPUT_BUFFER>() as u32,
                    ptr::null_mut(),
                    &raw mut *overlapped,
                )
            };
            let error = std::io::Error::last_os_error().raw_os_error();
            assert!(
                done == 0 && error == Some(ERROR_IO_PENDING.cast_signed()),
                "no oplock granted: {error:?}"
            );
            Self {
                file,
                _input: input,
                _output: output,
                _overlapped: overlapped,
                event,
            }
        }

        /// Whether another open has asked for the file within `millis`.
        pub fn is_asked(&self, millis: u32) -> bool {
            // SAFETY: the event is open for as long as `self` lives.
            unsafe { WaitForSingleObject(self.event.as_raw_handle(), millis) == WAIT_OBJECT_0 }
        }

        /// Lets go: closing the file gives the oplock up.
        pub fn release(self) {
            drop(self.file);
        }
    }
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let unique = format!(
            "agent-{name}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp")
            .join(unique);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        // Whatever the umask says: the agent refuses a folder that a group can change.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
