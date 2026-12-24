//! Disks of Windows. The list asks the system without any right on a disk. A disk is read with its
//! NTFS volumes from one set of shadow copies and everything else from the disk itself. It is
//! written after its volumes are locked and dismounted, and they stay so until the end.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;
use std::ptr;
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_disk::{Kind, Layout, LayoutError};
use hangar_backup_protocol::disk::{DiskId, DiskInfo, DiskPartition, DiskRefusal};
use hangar_backup_protocol::reason;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION, ERROR_NOT_READY,
    ERROR_NOT_SUPPORTED, ERROR_NO_MEDIA_IN_DRIVE, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    FindFirstVolumeW, FindNextVolumeW, FindVolumeClose, GetVolumeInformationW,
    GetVolumePathNamesForVolumeNameW, QueryDosDeviceW, FILE_FLAG_NO_BUFFERING,
    FILE_FLAG_WRITE_THROUGH,
};
use windows_sys::Win32::System::Ioctl::{
    PropertyStandardQuery, StorageAccessAlignmentProperty, StorageDeviceIdProperty,
    StorageDeviceProperty, DISK_GEOMETRY_EX, DRIVE_LAYOUT_INFORMATION_EX,
    FSCTL_ALLOW_EXTENDED_DASD_IO, FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME,
    IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, IOCTL_DISK_GET_LENGTH_INFO,
    IOCTL_DISK_IS_WRITABLE, IOCTL_DISK_UPDATE_PROPERTIES, IOCTL_STORAGE_QUERY_PROPERTY,
    PARTITION_INFORMATION_EX, PARTITION_INFORMATION_GPT, PARTITION_INFORMATION_MBR,
    PARTITION_STYLE_GPT, PARTITION_STYLE_MBR, STORAGE_ACCESS_ALIGNMENT_DESCRIPTOR,
    STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::device::Device;
use super::write::Target;
use super::{DiskError, DiskSource};
use crate::disk::{plan, volume_clusters, Composite, Used};
use crate::image::{Blocks, SourceError};
use crate::shadow::Snapshot;
use crate::shared::Said;

/// Not among the constants of the crate.
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
/// `PhysicalDrive0` to this one are looked for.
const MOST_DRIVES: u32 = 128;
/// `FVE_E_LOCKED_VOLUME`, what asking a volume locked by BitLocker answers.
const LOCKED_VOLUME: i32 = 0x8031_0000_u32 as i32;
const ERROR_WRITE_PROTECT: i32 = 19;
/// `BusTypeUsb`: what hangs on USB is taken along as easily as a medium.
const BUS_USB: i32 = 7;
/// How often a volume that another program has open is asked to be locked.
const LOCK_TRIES: u32 = 20;
/// The MBR types and GPT types of a dynamic disk and of Storage Spaces, whose volumes may span
/// disks.
const MBR_DYNAMIC: u8 = 0x42;
const GPT_SPANNING: [u128; 3] = [
    0x5808c8aa_7e8f_42e0_85d2_e1e90434cfb3,
    0xaf9b60a0_1431_4f62_bc68_3311714a69ad,
    0xe75caf8f_f680_4cee_afa3_b001e56efc2d,
];

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn from_wide(text: &[u16]) -> String {
    let end = text.iter().position(|unit| *unit == 0);
    String::from_utf16_lossy(&text[..end.unwrap_or(text.len())])
}

/// A control code with an optional input and an answer in `output`; how much of it was filled.
fn control(file: &File, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
    let mut length = 0;
    // SAFETY: the handle lives past the call, and both buffers are given with their sizes. No
    // request made here holds pointers in them.
    let done = unsafe {
        DeviceIoControl(
            file.as_raw_handle().cast::<c_void>(),
            code,
            if input.is_empty() {
                ptr::null()
            } else {
                input.as_ptr().cast()
            },
            input.len() as u32,
            if output.is_empty() {
                ptr::null_mut()
            } else {
                output.as_mut_ptr().cast()
            },
            output.len() as u32,
            &raw mut length,
            ptr::null_mut(),
        )
    };
    match done {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(length as usize),
    }
}

/// A plain value out of an answer, at any alignment.
///
/// # Safety
/// `T` must be a structure of numbers for which every bit pattern is a value: no `bool`, no
/// enum, no reference. A structure with a field of such a type is read field by field.
unsafe fn value<T>(bytes: &[u8], at: usize) -> Option<T> {
    let end = at.checked_add(size_of::<T>())?;
    let part = bytes.get(at..end)?;
    // SAFETY: the slice has the size of `T`, and the caller vouches for its bits.
    Some(unsafe { ptr::read_unaligned(part.as_ptr().cast()) })
}

/// Opened to ask only: no right on the disk or volume, which every user has.
fn ask(path: &str) -> io::Result<File> {
    OpenOptions::new().access_mode(0).share_mode(7).open(path)
}

fn property(file: &File, id: i32, output: &mut [u8]) -> io::Result<usize> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: id,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut input = [0u8; size_of::<STORAGE_PROPERTY_QUERY>()];
    // SAFETY: the array has the size of the structure, which is one of numbers.
    unsafe { ptr::write_unaligned(input.as_mut_ptr().cast(), query) };
    control(file, IOCTL_STORAGE_QUERY_PROPERTY, &input, output)
}

/// What tells a disk from others, asked of an open handle.
struct Told {
    model: String,
    serial: String,
    removable: bool,
    bytes: u64,
    sector: u32,
}

/// The identifier of the device identification page, for a disk without a serial number.
fn identifier(file: &File) -> Option<String> {
    let mut answer = [0u8; 1024];
    let got = property(file, StorageDeviceIdProperty, &mut answer).ok()?;
    identifier_in(answer.get(..got)?)
}

/// Only the kinds of identifier that are one of a kind in the world: EUI-64 and NAA (which Windows
/// calls the FCPH name). A vendor's own text is often the same on every disk of a model.
fn identifier_in(answer: &[u8]) -> Option<String> {
    const EUI64: u32 = 2;
    const NAA: u32 = 3;
    // `STORAGE_DEVICE_ID_DESCRIPTOR`: version, size, count, then the identifiers; each has code
    // set, type, size, offset of the next, association and the bytes.
    let number = |at: usize| Some(u32::from_le_bytes(answer.get(at..at + 4)?.try_into().ok()?));
    let short = |at: usize| Some(u16::from_le_bytes(answer.get(at..at + 2)?.try_into().ok()?));
    let mut at = 12;
    for _ in 0..number(8)? {
        let kind = number(at + 4)?;
        let size = usize::from(short(at + 8)?);
        let next = usize::from(short(at + 10)?);
        // Only what names the device itself.
        if matches!(kind, EUI64 | NAA) && number(at + 12)? == 0 {
            let bytes = answer.get(at + 16..at + 16 + size)?;
            if bytes.iter().any(|byte| *byte != 0) {
                return Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect());
            }
        }
        if next == 0 {
            break;
        }
        at += next;
    }
    None
}

/// What of a `STORAGE_DEVICE_DESCRIPTOR` is used.
struct Descriptor {
    removable: bool,
    vendor: u32,
    product: u32,
    serial: u32,
    bus: i32,
}

/// Read field by field: the structure holds a truth value, and whatever a driver answers there is
/// a byte, not a `bool`.
fn descriptor(answer: &[u8]) -> Option<Descriptor> {
    macro_rules! field {
        ($name:ident, $type:ty) => {{
            let at = std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, $name);
            let bytes = answer.get(at..at + size_of::<$type>())?;
            <$type>::from_le_bytes(bytes.try_into().ok()?)
        }};
    }
    Some(Descriptor {
        removable: field!(RemovableMedia, u8) != 0,
        vendor: field!(VendorIdOffset, u32),
        product: field!(ProductIdOffset, u32),
        serial: field!(SerialNumberOffset, u32),
        bus: field!(BusType, i32),
    })
}

fn told(file: &File) -> io::Result<Told> {
    let mut answer = [0u8; 2048];
    let got = property(file, StorageDeviceProperty, &mut answer)?;
    let answer = &answer[..got];
    let descriptor = descriptor(answer).ok_or(io::ErrorKind::InvalidData)?;
    let text = |offset: u32| {
        let bytes = answer
            .get(offset as usize..)
            .filter(|_| offset > 0)
            .unwrap_or_default();
        let end = bytes.iter().position(|byte| *byte == 0);
        let text = String::from_utf8_lossy(&bytes[..end.unwrap_or(bytes.len())]);
        text.trim().to_owned()
    };
    let mut geometry = [0u8; 256];
    control(file, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut geometry)?;
    // SAFETY: a structure of numbers.
    let geometry: DISK_GEOMETRY_EX =
        unsafe { value(&geometry, 0) }.ok_or(io::ErrorKind::InvalidData)?;
    let mut alignment = [0u8; size_of::<STORAGE_ACCESS_ALIGNMENT_DESCRIPTOR>()];
    let logical = property(file, StorageAccessAlignmentProperty, &mut alignment)
        .ok()
        // SAFETY: a structure of numbers.
        .and_then(|_| unsafe { value::<STORAGE_ACCESS_ALIGNMENT_DESCRIPTOR>(&alignment, 0) })
        .map(|found| found.BytesPerLogicalSector)
        .filter(|sector| *sector != 0);
    let serial = text(descriptor.serial);
    Ok(Told {
        model: format!("{} {}", text(descriptor.vendor), text(descriptor.product))
            .trim()
            .to_owned(),
        serial: match serial.is_empty() {
            true => identifier(file).unwrap_or_default(),
            false => serial,
        },
        removable: descriptor.removable || descriptor.bus == BUS_USB,
        bytes: u64::try_from(geometry.DiskSize).map_err(|_| io::ErrorKind::InvalidData)?,
        sector: logical.unwrap_or(geometry.Geometry.BytesPerSector),
    })
}

/// A partition as the system lists it.
struct Entry {
    number: u32,
    offset: u64,
    bytes: u64,
    spanning: bool,
}

fn partitions(file: &File) -> Vec<Entry> {
    let mut answer = vec![0u8; 64 * 1024];
    if control(file, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[], &mut answer).is_err() {
        return Vec::new();
    }
    let number = |at: usize| {
        let bytes = answer.get(at..at + 4).and_then(|four| four.try_into().ok());
        bytes.map(u32::from_le_bytes).unwrap_or(0)
    };
    let (style, count) = (number(0).cast_signed(), number(4).min(256));
    let first = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    (0..count as usize)
        .filter_map(|index| {
            entry(
                &answer,
                first + index * size_of::<PARTITION_INFORMATION_EX>(),
                style,
            )
        })
        .collect()
}

/// One `PARTITION_INFORMATION_EX` at `at`, read field by field: it holds truth values.
fn entry(answer: &[u8], at: usize, style: i32) -> Option<Entry> {
    let union = at + std::mem::offset_of!(PARTITION_INFORMATION_EX, Anonymous);
    let spanning = if style == PARTITION_STYLE_GPT {
        let at = union + std::mem::offset_of!(PARTITION_INFORMATION_GPT, PartitionType);
        // A GUID: its first three parts are numbers of this computer, the last eight bytes in
        // their order.
        let bytes: [u8; 16] = answer.get(at..at + 16)?.try_into().ok()?;
        let kind = u128::from(u32::from_le_bytes(bytes[0..4].try_into().ok()?)) << 96
            | u128::from(u16::from_le_bytes(bytes[4..6].try_into().ok()?)) << 80
            | u128::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?)) << 64
            | u128::from(u64::from_be_bytes(bytes[8..16].try_into().ok()?));
        GPT_SPANNING.contains(&kind)
    } else if style == PARTITION_STYLE_MBR {
        let at = union + std::mem::offset_of!(PARTITION_INFORMATION_MBR, PartitionType);
        let kind = *answer.get(at)?;
        // Empty slots and the extended partition are no partitions of their own.
        if matches!(kind, 0 | 0x05 | 0x0F) {
            return None;
        }
        kind == MBR_DYNAMIC
    } else {
        return None;
    };
    let eight = |field: usize| {
        let bytes = answer.get(at + field..at + field + 8)?;
        u64::try_from(i64::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let number = at + std::mem::offset_of!(PARTITION_INFORMATION_EX, PartitionNumber);
    let number = u32::from_le_bytes(answer.get(number..number + 4)?.try_into().ok()?);
    let bytes = eight(std::mem::offset_of!(
        PARTITION_INFORMATION_EX,
        PartitionLength
    ))?;
    let offset = eight(std::mem::offset_of!(
        PARTITION_INFORMATION_EX,
        StartingOffset
    ))?;
    (bytes > 0).then_some(Entry {
        number,
        offset,
        bytes,
        spanning,
    })
}

#[derive(Clone)]
struct Volume {
    /// `\\?\Volume{...}\`.
    name: String,
    /// Disk number, offset and length of every stretch.
    extents: Vec<(u32, u64, u64)>,
    mounts: Vec<String>,
    file_system: Option<String>,
    locked: bool,
}

impl Volume {
    /// What a program opens to work on the volume itself.
    fn device(&self) -> &str {
        self.name.trim_end_matches('\\')
    }

    fn shown(&self) -> String {
        match self.mounts.first() {
            Some(mount) => mount.trim_end_matches('\\').to_owned(),
            None => "a volume without a drive letter".to_owned(),
        }
    }
}

fn extents(volume: &File) -> io::Result<Vec<(u32, u64, u64)>> {
    let mut answer = [0u8; 8 + 24 * 64];
    let got = control(
        volume,
        IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
        &[],
        &mut answer,
    )?;
    let answer = &answer[..got];
    let four = |at: usize| Some(u32::from_le_bytes(answer.get(at..at + 4)?.try_into().ok()?));
    let eight = |at: usize| Some(u64::from_le_bytes(answer.get(at..at + 8)?.try_into().ok()?));
    let count = four(0).unwrap_or(0) as usize;
    (0..count)
        .map(|index| {
            let at = 8 + index * 24;
            Some((four(at)?, eight(at + 8)?, eight(at + 16)?))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// What one question to a volume or a disk came to.
enum Answer<T> {
    Is(T),
    /// There is nothing of the kind: no drive of that number, no medium, a volume on no disk.
    Nothing,
    /// It may be there, and it cannot be told what it is.
    Failed,
}

/// What a row of questions came to. Without `complete` something of this computer is not known,
/// and nothing may be concluded from what is missing.
struct Asked<T> {
    found: Vec<T>,
    complete: bool,
}

/// Whether the error says that there is nothing to ask about, not that asking did not work.
fn nothing_there(error: &io::Error) -> bool {
    // An optical drive or a floppy has no extents; a reader without a medium is not ready.
    const NONE: [u32; 5] = [
        ERROR_INVALID_FUNCTION,
        ERROR_FILE_NOT_FOUND,
        ERROR_NOT_READY,
        ERROR_NOT_SUPPORTED,
        ERROR_NO_MEDIA_IN_DRIVE,
    ];
    let code = error.raw_os_error().map(i32::cast_unsigned);
    code.is_some_and(|code| NONE.contains(&code))
}

fn answered<T>(error: &io::Error) -> Answer<T> {
    match nothing_there(error) {
        true => Answer::Nothing,
        false => Answer::Failed,
    }
}

/// Where a volume is mounted: an error is not the same as nowhere.
fn mounts(wide_name: &[u16]) -> io::Result<Vec<String>> {
    let mut paths = vec![0u16; 32 * 1024];
    let mut length = 0;
    // SAFETY: the name ends with a zero, and the buffer is given with its length.
    let found = unsafe {
        GetVolumePathNamesForVolumeNameW(
            wide_name.as_ptr(),
            paths.as_mut_ptr(),
            paths.len() as u32,
            &raw mut length,
        )
    };
    if found == 0 {
        return Err(io::Error::last_os_error());
    }
    // Strings one after the other, each with its zero.
    Ok(paths
        .split(|unit| *unit == 0)
        .take_while(|path| !path.is_empty())
        .map(String::from_utf16_lossy)
        .collect())
}

/// Everything about one volume.
fn volume(name: String) -> Answer<Volume> {
    let extents = match ask(name.trim_end_matches('\\')).and_then(|file| extents(&file)) {
        Ok(extents) if extents.is_empty() => return Answer::Nothing,
        Ok(extents) => extents,
        Err(error) => return answered(&error),
    };
    let wide_name = wide(&name);
    let Ok(mounts) = mounts(&wide_name) else {
        return Answer::Failed;
    };
    let mut kind = [0u16; 64];
    // SAFETY: the name ends with a zero, and the buffer is given with its length; everything else
    // is left out.
    let named = unsafe {
        GetVolumeInformationW(
            wide_name.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            kind.as_mut_ptr(),
            kind.len() as u32,
        )
    };
    let locked = named == 0 && io::Error::last_os_error().raw_os_error() == Some(LOCKED_VOLUME);
    Answer::Is(Volume {
        file_system: (named != 0).then(|| from_wide(&kind)),
        locked,
        name,
        extents,
        mounts,
    })
}

fn volume_names() -> Asked<String> {
    let mut names = Vec::new();
    let mut name = [0u16; 64];
    // SAFETY: the buffer is given with its length.
    let search = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if search == INVALID_HANDLE_VALUE {
        return Asked {
            found: names,
            complete: false,
        };
    }
    let complete = loop {
        names.push(from_wide(&name));
        // SAFETY: the search is open and the buffer is given with its length.
        let next = unsafe { FindNextVolumeW(search, name.as_mut_ptr(), name.len() as u32) };
        if next == 0 {
            let end = io::Error::last_os_error().raw_os_error();
            break end == Some(ERROR_NO_MORE_FILES.cast_signed());
        }
        if names.len() > 1024 {
            break false;
        }
    };
    // SAFETY: the search is open and closed once.
    unsafe { FindVolumeClose(search) };
    Asked {
        found: names,
        complete,
    }
}

/// Runs `probe` for every key on a thread of its own and takes what answers within `limit`. A
/// thread stuck on a dead disk is left behind; after a few of them the key is not asked any more.
/// Whoever did not answer makes the answer incomplete.
fn probe_all<K, T>(keys: Vec<K>, limit: Duration, probe: fn(K) -> Answer<T>) -> Asked<T>
where
    K: ToString + Send + 'static,
    T: Send + 'static,
{
    static STUCK: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let stuck = || STUCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (sender, receiver) = mpsc::channel();
    let mut asked = 0;
    let mut complete = true;
    for (order, key) in keys.into_iter().enumerate() {
        let name = key.to_string();
        // Other lists may be asking at the same moment; only those that hang stay noted.
        if stuck().iter().filter(|known| **known == name).count() >= 4 {
            complete = false;
            continue;
        }
        stuck().push(name.clone());
        let sender = sender.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            let found = probe(key);
            let mut stuck = STUCK.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = stuck.iter().position(|known| *known == name) {
                stuck.swap_remove(at);
            }
            let _ = sender.send((order, found));
        });
        match spawned {
            Ok(_) => asked += 1,
            Err(_) => complete = false,
        }
    }
    drop(sender);
    let deadline = Instant::now() + limit;
    let mut found = Vec::new();
    for _ in 0..asked {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok((order, answer)) = receiver.recv_timeout(left) else {
            complete = false;
            break;
        };
        match answer {
            Answer::Is(answer) => found.push((order, answer)),
            Answer::Nothing => {}
            Answer::Failed => complete = false,
        }
    }
    found.sort_by_key(|(order, _)| *order);
    Asked {
        found: found.into_iter().map(|(_, answer)| answer).collect(),
        complete,
    }
}

fn volumes(limit: Duration) -> Asked<Volume> {
    let names = volume_names();
    let mut volumes = probe_all(names.found, limit, volume);
    volumes.complete &= names.complete;
    volumes
}

/// What the program may do with disks: only an elevated one anything.
fn elevated() -> bool {
    let mut token = ptr::null_mut();
    // SAFETY: the pseudo handle of this process, and the place for the token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut length = 0;
    // SAFETY: the token is open, and the structure is given with its size.
    let got = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &raw mut length,
        )
    };
    // SAFETY: opened above and closed once.
    unsafe { CloseHandle(token) };
    got != 0 && elevation.TokenIsElevated != 0
}

/// The device name of the partition the boot manager lies on.
fn system_partition() -> Option<String> {
    let key = wide(r"SYSTEM\Setup");
    let value = wide("SystemPartition");
    let mut data = [0u16; 512];
    let mut length = size_of_val(&data) as u32;
    // SAFETY: both names end with a zero, and the buffer is given with its size in bytes.
    let code = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &raw mut length,
        )
    };
    (code == 0).then(|| from_wide(&data))
}

/// The device name (`\Device\HarddiskVolumeN`) of a volume.
fn nt_name(volume: &Volume) -> Option<String> {
    let name = wide(volume.device().trim_start_matches(r"\\?\"));
    let mut target = [0u16; 512];
    // SAFETY: the name ends with a zero, and the buffer is given with its length.
    let got = unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), target.len() as u32) };
    (got != 0).then(|| from_wide(&target))
}

fn windows_folder() -> String {
    let mut folder = [0u16; 512];
    // SAFETY: the buffer is given with its length.
    let got = unsafe { GetWindowsDirectoryW(folder.as_mut_ptr(), folder.len() as u32) };
    match got {
        0 => r"C:\Windows".to_owned(),
        _ => from_wide(&folder),
    }
}

/// Whether `path` lies on this volume, by the longest mount point of all of them.
fn holding<'a>(volumes: &'a [Volume], path: &Path) -> Option<&'a Volume> {
    let path = path.to_string_lossy().to_lowercase();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned();
    volumes
        .iter()
        .flat_map(|volume| volume.mounts.iter().map(move |mount| (mount, volume)))
        .filter(|(mount, _)| path.starts_with(&mount.to_lowercase()))
        .max_by_key(|(mount, _)| mount.len())
        .map(|(_, volume)| volume)
}

/// The disks that hold the running system. Without the volume of Windows and the one of the boot
/// manager it cannot be told, which is not the same as none.
fn system_disks(volumes: &[Volume]) -> Option<Vec<u32>> {
    let boot = system_partition()?;
    let windows = holding(volumes, Path::new(&windows_folder()))?;
    let boot = volumes
        .iter()
        .find(|volume| nt_name(volume).as_ref() == Some(&boot))?;
    Some(
        [windows, boot]
            .iter()
            .flat_map(|volume| volume.extents.iter().map(|extent| extent.0))
            .collect(),
    )
}

/// What one disk says of itself.
struct Probed {
    number: u32,
    told: Told,
    entries: Vec<Entry>,
    read_only: bool,
}

fn probe(number: u32) -> Answer<Probed> {
    let file = match ask(&drive(number)) {
        Ok(file) => file,
        Err(error) => return answered(&error),
    };
    let told = match told(&file) {
        // A card reader without a card has no size.
        Ok(told) if told.bytes == 0 => return Answer::Nothing,
        Ok(told) => told,
        Err(error) => return answered(&error),
    };
    let read_only = control(&file, IOCTL_DISK_IS_WRITABLE, &[], &mut [])
        .is_err_and(|error| error.raw_os_error() == Some(ERROR_WRITE_PROTECT));
    Answer::Is(Probed {
        number,
        entries: partitions(&file),
        told,
        read_only,
    })
}

fn drive(number: u32) -> String {
    format!(r"\\.\PhysicalDrive{number}")
}

fn number_of(path: &str) -> Option<u32> {
    path.strip_prefix(r"\\.\PhysicalDrive")?.parse().ok()
}

pub fn list(limit: Duration) -> Vec<DiskInfo> {
    let found = probe_all((0..MOST_DRIVES).collect(), limit, probe);
    let volumes = volumes(limit);
    let system = system_disks(&volumes.found);
    let own = std::env::current_exe()
        .ok()
        .and_then(|path| holding(&volumes.found, &path).cloned());
    let drives_known = found.complete;
    let known = Known {
        rights: elevated(),
        system,
        own,
    };
    assemble(found.found, drives_known, &volumes, &known)
}

/// What is known of this computer apart from its disks and volumes.
struct Known {
    rights: bool,
    /// `None` when the disks of the running system cannot be told.
    system: Option<Vec<u32>>,
    /// The volume of the agent itself, whose disk must not be written over.
    own: Option<Volume>,
}

/// The list of the disks. When anything of this computer is not known, none of them is offered as
/// a target: a volume that did not answer may lie on any, and a disk that did not answer may carry
/// the same identity as one that did.
fn assemble(
    found: Vec<Probed>,
    drives_known: bool,
    volumes: &Asked<Volume>,
    known: &Known,
) -> Vec<DiskInfo> {
    let unknown = if !drives_known {
        Some(DiskRefusal::NoIdentity)
    } else if !volumes.complete || known.system.is_none() {
        Some(DiskRefusal::InUse)
    } else {
        None
    };
    let Known {
        rights,
        system,
        own,
    } = known;
    found
        .into_iter()
        .map(|disk| {
            let number = disk.number;
            let on: Vec<&Volume> = volumes
                .found
                .iter()
                .filter(|volume| volume.extents.iter().any(|extent| extent.0 == number))
                .collect();
            let is_system = system
                .as_ref()
                .is_some_and(|system| system.contains(&number));
            let spanning = disk.entries.iter().any(|entry| entry.spanning)
                || on.iter().any(|volume| volume.extents.len() > 1);
            let has_own = own
                .as_ref()
                .is_some_and(|own| own.extents.iter().any(|extent| extent.0 == number));
            let both = if !rights {
                Some(DiskRefusal::NoRights)
            } else if spanning || !matches!(disk.told.sector, 512 | 4096) {
                Some(DiskRefusal::Unsupported)
            } else {
                None
            };
            let locked = on.iter().any(|volume| volume.locked);
            let no_restore = both.or(if is_system {
                Some(DiskRefusal::System)
            } else if has_own {
                Some(DiskRefusal::InUse)
            } else {
                disk.read_only.then_some(DiskRefusal::ReadOnly).or(unknown)
            });
            let partitions = disk
                .entries
                .iter()
                .map(|entry| {
                    let volume = on.iter().find(|volume| {
                        volume
                            .extents
                            .iter()
                            .any(|extent| extent.0 == number && extent.1 == entry.offset)
                    });
                    DiskPartition {
                        number: entry.number,
                        offset: entry.offset,
                        bytes: entry.bytes,
                        file_system: volume.and_then(|volume| volume.file_system.clone()),
                        mounts: volume
                            .map(|volume| volume.mounts.clone())
                            .unwrap_or_default(),
                    }
                })
                .collect();
            DiskInfo {
                path: drive(number),
                model: disk.told.model,
                id: DiskId {
                    serial: disk.told.serial,
                    bytes: disk.told.bytes,
                },
                sector: if disk.told.sector == 4096 { 4096 } else { 512 },
                removable: disk.told.removable,
                system: is_system,
                partitions,
                no_backup: both.or(locked.then_some(DiskRefusal::EncryptedLocked)),
                no_restore,
            }
        })
        .collect()
}

/// The disk, opened and seen to be the one that was listed.
fn open_disk(disk: &DiskInfo, write: bool) -> Result<Device, DiskError> {
    let mut options = OpenOptions::new();
    options.read(true).write(write).share_mode(7);
    let flags = match write {
        true => FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH,
        false => FILE_FLAG_NO_BUFFERING,
    };
    let file = options
        .custom_flags(flags)
        .open(&disk.path)
        .map_err(DiskError::Open)?;
    let now = told(&file).map_err(DiskError::Open)?;
    if now.serial != disk.id.serial || now.bytes != disk.id.bytes {
        return Err(DiskError::Missing);
    }
    Ok(Device::new(file, disk.id.bytes, disk.sector))
}

/// A volume, or the shadow copy of one, read in whole sectors.
struct VolumeSource {
    device: Device,
    /// The size of the NTFS file system, when the device does not give what lies behind it; its
    /// last sector there is a copy of the first one.
    short: Option<u64>,
}

impl Blocks for VolumeSource {
    fn len(&self) -> u64 {
        match self.short {
            Some(end) => end + u64::from(self.device.sector),
            None => self.device.len,
        }
    }

    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        let Some(end) = self.short else {
            return Blocks::read_at(&mut self.device, at, len);
        };
        let wanted = at + u64::from(len);
        let from_device = end.min(wanted).saturating_sub(at);
        let mut bytes = match from_device {
            0 => Vec::new(),
            some => Blocks::read_at(&mut self.device, at, some as u32)?,
        };
        if wanted > end {
            let sector = self.device.sector;
            let boot = Blocks::read_at(&mut self.device, 0, sector)?;
            let from = at.max(end) - end;
            let to = wanted - end;
            let part = boot
                .get(from as usize..to as usize)
                .ok_or(SourceError::Short { at })?;
            bytes.extend_from_slice(part);
        }
        Ok(bytes)
    }
}

/// The size of the NTFS file system whose boot sector this is, without its backup boot sector.
fn ntfs_bytes(boot: &[u8]) -> Option<u64> {
    if boot.get(3..11)? != b"NTFS    " {
        return None;
    }
    let sector = u16::from_le_bytes(boot.get(11..13)?.try_into().ok()?);
    let sectors = u64::from_le_bytes(boot.get(40..48)?.try_into().ok()?);
    sectors.checked_mul(u64::from(sector))
}

/// Opens the shadow copy of a volume of `partition` bytes with only its used clusters.
fn shadow_volume(device: &str, partition: u64, sector: u32) -> io::Result<Box<dyn Blocks + Send>> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(7)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(device)?;
    // So that what lies behind the file system can be read too; not every device knows it.
    let _ = control(&file, FSCTL_ALLOW_EXTENDED_DASD_IO, &[], &mut []);
    let mut length = [0u8; 8];
    control(&file, IOCTL_DISK_GET_LENGTH_INFO, &[], &mut length)?;
    let len = u64::from_le_bytes(length).min(partition);
    let clusters = volume_clusters(&file);
    let mut volume = Device::new(file, len, sector);
    let mut boot = [0u8; 512];
    volume.read(0, &mut boot)?;
    let end = ntfs_bytes(&boot).ok_or(io::ErrorKind::InvalidData)?;
    // The last sector of the partition holds the backup boot sector, behind the file system.
    let mut last = [0u8; 512];
    let tail_readable = len > 512 && volume.read(len - 512, &mut last).is_ok();
    let short = (!tail_readable && end < partition).then_some(end);
    let source = VolumeSource {
        device: volume,
        short,
    };
    Ok(match clusters {
        Ok(clusters) => Box::new(Used {
            volume: source,
            clusters,
        }),
        // Without the map the volume is read whole.
        Err(error) => {
            crate::log::log(format!(
                "the used clusters of a shadow copy are not told, it is read whole: {error}"
            ));
            Box::new(source)
        }
    })
}

/// Locks a volume for this program alone. Held until the handle is closed.
fn lock(volume: &str) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(7)
        .open(volume)?;
    let mut tried = 0;
    loop {
        match control(&file, FSCTL_LOCK_VOLUME, &[], &mut []) {
            Ok(_) => return Ok(file),
            Err(error) if tried == LOCK_TRIES => return Err(error),
            // A virus scanner or the indexer may hold it for a moment.
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
        tried += 1;
    }
}

/// A volume without a shadow copy that somebody could write to: kept from that for the run, or,
/// when it is in use, said to have been read as it was.
fn keep_still(volume: &Volume, locked: &mut Vec<File>, warnings: &mut Vec<(String, Said)>) {
    match lock(volume.device()) {
        Ok(held) => locked.push(held),
        Err(_) => {
            let text = format!(
                "{} was read while it was in use; it may not be consistent.",
                volume.shown()
            );
            let said = Said::about(reason::DISK_VOLUME_LIVE, volume.shown(), text);
            warnings.push((volume.shown(), said));
        }
    }
}

struct WindowsSource {
    /// The logical sector size of the disk, as the system tells it.
    sector: u32,
    disk: Composite,
    layout: Option<Layout>,
    path: String,
    warnings: Vec<(String, Said)>,
    /// Volumes without shadow copies, kept from being written while they are read.
    _locked: Vec<File>,
    /// Released when the source is dropped.
    _snapshot: Option<Snapshot>,
}

impl Blocks for WindowsSource {
    fn len(&self) -> u64 {
        self.disk.len()
    }

    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        self.disk.read_at(at, len)
    }

    fn is_free(&mut self, at: u64, len: u32) -> bool {
        self.disk.is_free(at, len)
    }

    fn sector(&self) -> Option<u32> {
        Some(self.sector)
    }
}

impl DiskSource for WindowsSource {
    /// The partition table must still be the one the volumes were taken by.
    fn finish(&mut self) -> Result<(), DiskError> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(7)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(&self.path)
            .map_err(DiskError::Open)?;
        let sector = self.layout.as_ref().map_or(512, |layout| layout.sector);
        let now = told(&file).map_err(DiskError::Open)?;
        let mut device = Device::new(file, now.bytes, sector);
        let layout = Layout::read_with_sector(&mut device, Some(sector));
        match layout {
            Ok(layout) if places(&layout) == places(&self.layout) => Ok(()),
            _ => Err(DiskError::Changed),
        }
    }

    fn warnings(&self) -> Vec<(String, Said)> {
        self.warnings.clone()
    }
}

/// Where the partitions of a table lie.
fn places(layout: &Option<Layout>) -> Vec<(u64, u64)> {
    let partitions = layout.iter().flat_map(|layout| &layout.partitions);
    partitions
        .map(|partition| (partition.offset, partition.len))
        .collect()
}

/// Every volume of this computer, or an error: one that is not known would be read while it is
/// written to, or written over while it is in use.
fn all_of(volumes: Asked<Volume>) -> Result<Vec<Volume>, DiskError> {
    match volumes.complete {
        true => Ok(volumes.found),
        false => Err(DiskError::Unsupported(
            "not every volume of this computer answered".to_owned(),
        )),
    }
}

/// The volumes on the disk that is to be written, when it can be told that it is none of the
/// running system.
fn may_write(
    volumes: Asked<Volume>,
    system: impl FnOnce(&[Volume]) -> Option<Vec<u32>>,
    number: u32,
) -> Result<Vec<Volume>, DiskError> {
    let all = all_of(volumes)?;
    let Some(system) = system(&all) else {
        return Err(DiskError::Unsupported(
            "the disks of the running system cannot be told".to_owned(),
        ));
    };
    if system.contains(&number) {
        return Err(DiskError::Refused(DiskRefusal::System));
    }
    let on = |volume: &Volume| volume.extents.iter().any(|extent| extent.0 == number);
    Ok(all.into_iter().filter(on).collect())
}

pub fn open_source(
    disk: &DiskInfo,
    halted: &dyn Fn() -> bool,
) -> Result<Box<dyn DiskSource>, DiskError> {
    let number = number_of(&disk.path).ok_or(DiskError::Missing)?;
    let mut device = open_disk(disk, false)?;
    let mut layout =
        Layout::read_with_sector(&mut device, Some(disk.sector)).map_err(|error| match error {
            LayoutError::Read(error) => DiskError::Open(error),
            error => DiskError::Table(error.to_string()),
        })?;
    let on: Vec<Volume> = all_of(volumes(super::DISK_LIMIT))?
        .into_iter()
        .filter(|volume| volume.extents.iter().any(|extent| extent.0 == number))
        .collect();
    if let Some(volume) = on.iter().find(|volume| volume.extents.len() > 1) {
        let text = format!("{} spans more than one stretch of disks", volume.shown());
        return Err(DiskError::Unsupported(text));
    }
    let at = |offset: u64| on.iter().find(|volume| volume.extents[0].1 == offset);
    // The partitions read from a shadow copy, with their volumes.
    let mut shadowed: Vec<(u32, u64, String)> = Vec::new();
    let mut warnings = Vec::new();
    let mut locked = Vec::new();
    for partition in layout.iter_mut().flat_map(|layout| &mut layout.partitions) {
        let volume = at(partition.offset);
        let first = hangar_backup_disk::ReadAt::read_at(&mut device, partition.offset, 512)
            .map_err(DiskError::Open)?;
        let bitlocker = first.get(3..11) == Some(b"-FVE-FS-");
        let Some(volume) = volume else {
            if bitlocker {
                let what = format!("partition {}", partition.number);
                return Err(DiskError::Locked(what));
            }
            if partition.ntfs && partition.kind == Kind::Data {
                let text = format!("partition {} has no volume", partition.number);
                return Err(DiskError::Unsupported(text));
            }
            continue;
        };
        if volume.locked {
            return Err(DiskError::Locked(volume.shown()));
        }
        // By its boot sector too: a volume that does not name its file system is not thereby
        // another one.
        let ntfs = partition.ntfs
            || volume
                .file_system
                .as_deref()
                .is_some_and(|name| name == "NTFS");
        // An NTFS volume with a drive letter is in use, whatever type the table gives it. An
        // unlocked BitLocker volume is read through its shadow copy, in the clear.
        if ntfs && (partition.kind == Kind::Data || !volume.mounts.is_empty() || bitlocker) {
            partition.ntfs = true;
            partition.kind = Kind::Data;
            shadowed.push((partition.number, partition.len, volume.name.clone()));
        } else {
            keep_still(volume, &mut locked, &mut warnings);
        }
    }
    // A disk without a table is one volume, which has no partition above.
    if layout.is_none() {
        for volume in &on {
            keep_still(volume, &mut locked, &mut warnings);
        }
    }
    let extents = plan(layout.as_ref(), disk.id.bytes);
    let mut snapshot = None;
    let mut sources = Vec::new();
    if !shadowed.is_empty() {
        let names: Vec<String> = shadowed.iter().map(|(_, _, name)| name.clone()).collect();
        let (set, devices) = Snapshot::of_volumes(&names, halted)
            .map_err(|error| DiskError::Unsupported(error.to_string()))?;
        for ((partition, len, _), device) in shadowed.iter().zip(devices) {
            let volume = shadow_volume(&device, *len, disk.sector).map_err(DiskError::Open)?;
            sources.push((*partition, volume));
        }
        snapshot = Some(set);
    }
    Ok(Box::new(WindowsSource {
        sector: disk.sector,
        disk: Composite::new(Box::new(device), extents, sources),
        layout,
        path: disk.path.clone(),
        warnings,
        _locked: locked,
        _snapshot: snapshot,
    }))
}

struct WindowsTarget {
    device: Device,
    /// The volumes that were on the disk, locked and dismounted until the end.
    _volumes: Vec<File>,
}

impl Target for WindowsTarget {
    fn len(&self) -> u64 {
        self.device.len
    }

    fn sector(&self) -> u32 {
        self.device.sector
    }

    fn write_at(&mut self, at: u64, bytes: &[u8]) -> io::Result<()> {
        self.device.write(at, bytes)
    }

    fn read_at(&mut self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.device.read(at, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.device.file.sync_all()
    }

    fn table_changed(&mut self) -> io::Result<()> {
        control(
            &self.device.file,
            IOCTL_DISK_UPDATE_PROPERTIES,
            &[],
            &mut [],
        )
        .map(|_| ())
    }
}

pub fn open_target(disk: &DiskInfo) -> Result<Box<dyn Target>, DiskError> {
    let number = number_of(&disk.path).ok_or(DiskError::Missing)?;
    let device = open_disk(disk, true)?;
    let mut held = Vec::new();
    // Looked at once more, now that the disk is open.
    let on = may_write(volumes(super::DISK_LIMIT), system_disks, number)?;
    for volume in &on {
        let file = lock(volume.device()).map_err(|_| DiskError::Refused(DiskRefusal::InUse))?;
        control(&file, FSCTL_DISMOUNT_VOLUME, &[], &mut [])
            .map_err(|_| DiskError::Refused(DiskRefusal::InUse))?;
        held.push(file);
    }
    Ok(Box::new(WindowsTarget {
        device,
        _volumes: held,
    }))
}

#[cfg(test)]
mod tests;
