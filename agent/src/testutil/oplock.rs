//! Holds a file back with an oplock, for tests in the crate and beside it.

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
    /// The strongest there is: every other open waits for it.
    pub fn new(path: &Path) -> Self {
        Self::of(path, OPLOCK_LEVEL_CACHE_WRITE)
    }

    /// Without the write cache, as of one that only reads: an open for reading does not wait, a
    /// rename over the file does.
    #[allow(dead_code)] // Not every program that includes this module asks for it.
    pub fn of_a_reader(path: &Path) -> Self {
        Self::of(path, 0)
    }

    fn of(path: &Path, write: u32) -> Self {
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
            RequestedOplockLevel: OPLOCK_LEVEL_CACHE_READ | OPLOCK_LEVEL_CACHE_HANDLE | write,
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
