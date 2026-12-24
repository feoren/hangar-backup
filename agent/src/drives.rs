//! The drives of the computer, each with the number of its volume, which stays when the letter or
//! the mount point changes. Only asked, nothing is opened that would have to be read.

use std::time::Duration;

use hangar_backup_protocol::agent::MAX_DRIVES;
use hangar_backup_protocol::ease::Drive;

/// Every drive with something in it that a backup could read or go to.
pub fn list() -> Vec<Drive> {
    #[cfg(feature = "test-hooks")]
    crate::testing::count_drives();
    #[cfg(feature = "test-hooks")]
    if crate::testing::drives_hidden() {
        return Vec::new();
    }
    let mut drives = system::list();
    drives.truncate(MAX_DRIVES);
    drives
}

/// As [`list`] on a thread of its own, and nothing when a dead drive does not answer in time.
pub async fn now(limit: Duration) -> Vec<Drive> {
    let listed = tokio::task::spawn_blocking(list);
    let listed = tokio::time::timeout(limit, listed).await;
    listed.ok().and_then(Result::ok).unwrap_or_default()
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::ptr::null_mut;

    use hangar_backup_protocol::ease::Drive;
    use windows_sys::Win32::Storage::FileSystem::{
        BusTypeUsb, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        GetVolumeNameForVolumeMountPointW,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY,
        STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn text(buffer: &[u16]) -> String {
        let end = buffer.iter().position(|unit| *unit == 0);
        String::from_utf16_lossy(&buffer[..end.unwrap_or(buffer.len())])
    }

    pub fn list() -> Vec<Drive> {
        // SAFETY: the call takes nothing and returns a bit per letter.
        let letters = unsafe { GetLogicalDrives() };
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        (0..26_u8)
            .filter(|index| letters & (1 << index) != 0)
            .filter_map(|index| drive(char::from(b'A' + index), &system))
            .collect()
    }

    fn drive(letter: char, system: &str) -> Option<Drive> {
        let path = format!("{letter}:");
        let root = wide(&format!("{letter}:\\"));
        // SAFETY: `root` ends with a zero.
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
            return None;
        }
        let (mut size, mut free) = (0, 0);
        // SAFETY: `root` ends with a zero, and the call writes into the two numbers only.
        let asked =
            unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &raw mut free, &raw mut size, null_mut()) };
        // A reader without a card.
        if asked == 0 {
            return None;
        }
        let mut label = [0_u16; 261];
        // SAFETY: the buffer is given with its length, everything else is left out.
        let named = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        };
        let mut volume = [0_u16; 64];
        // SAFETY: the buffer is given with its length.
        let found = unsafe {
            GetVolumeNameForVolumeMountPointW(
                root.as_ptr(),
                volume.as_mut_ptr(),
                volume.len() as u32,
            )
        };
        // `\\?\Volume{...}\`; the braces and what is between them name it.
        let volume = (found != 0).then(|| text(&volume)).and_then(|name| {
            let from = name.find('{')?;
            let to = name.rfind('}')?;
            name.get(from..=to).map(str::to_owned)
        });
        Some(Drive {
            label: (named != 0)
                .then(|| text(&label))
                .filter(|label| !label.is_empty()),
            volume,
            removable: kind == DRIVE_REMOVABLE || on_usb(letter),
            system: path.eq_ignore_ascii_case(system),
            path,
            size,
            free,
        })
    }

    /// External disks call themselves fixed; the bus tells.
    fn on_usb(letter: char) -> bool {
        // No access is asked for, which every user may do.
        let Ok(volume) = OpenOptions::new()
            .access_mode(0)
            .open(format!("\\\\.\\{letter}:"))
        else {
            return false;
        };
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        // SAFETY: a plain structure of numbers, for which zero is a value.
        let mut found: STORAGE_DEVICE_DESCRIPTOR = unsafe { std::mem::zeroed() };
        let mut length = 0;
        // SAFETY: both structures are given with their sizes, and the handle lives past the call.
        let asked = unsafe {
            DeviceIoControl(
                volume.as_raw_handle().cast::<c_void>(),
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&raw const query).cast(),
                size_of_val(&query) as u32,
                (&raw mut found).cast(),
                size_of_val(&found) as u32,
                &raw mut length,
                null_mut(),
            )
        };
        asked != 0 && found.BusType == BusTypeUsb
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    use hangar_backup_protocol::ease::Drive;

    pub fn list() -> Vec<Drive> {
        let Ok(mounts) = fs::read_to_string("/proc/self/mountinfo") else {
            return Vec::new();
        };
        let volumes = named("/dev/disk/by-uuid");
        let labels = named("/dev/disk/by-label");
        let mut seen = HashSet::new();
        super::mounts(&mounts)
            .into_iter()
            .filter_map(|(point, source)| {
                let device = fs::canonicalize(&source).unwrap_or_else(|_| PathBuf::from(&source));
                if !seen.insert(device.clone()) {
                    return None;
                }
                let found = rustix::fs::statvfs(point.as_str()).ok()?;
                let of = |names: &[(String, PathBuf)]| {
                    let found = names.iter().find(|(_, at)| *at == device);
                    found.map(|(name, _)| name.clone())
                };
                Some(Drive {
                    label: of(&labels),
                    volume: of(&volumes),
                    removable: removable(&device),
                    system: point == "/",
                    size: found.f_blocks.saturating_mul(found.f_frsize),
                    free: found.f_bavail.saturating_mul(found.f_frsize),
                    path: point,
                })
            })
            .collect()
    }

    /// The names in a folder of `/dev/disk` and the devices they stand for.
    fn named(folder: &str) -> Vec<(String, PathBuf)> {
        let Ok(entries) = fs::read_dir(folder) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let device = fs::canonicalize(entry.path()).ok()?;
                Some((name.replace("\\x20", " "), device))
            })
            .collect()
    }

    fn removable(device: &Path) -> bool {
        let Some(name) = device.file_name() else {
            return false;
        };
        let Ok(at) = fs::canonicalize(Path::new("/sys/class/block").join(name)) else {
            return false;
        };
        let flag = |folder: &Path| {
            fs::read_to_string(folder.join("removable")).is_ok_and(|text| text.trim() == "1")
        };
        at.components().any(|part| {
            part.as_os_str()
                .to_str()
                .is_some_and(|part| part.starts_with("usb"))
        }) || flag(&at)
            || at.parent().is_some_and(flag)
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::fs;
    use std::process::Command;

    use hangar_backup_protocol::ease::Drive;

    pub fn list() -> Vec<Drive> {
        let mut points = vec!["/".to_owned()];
        for entry in fs::read_dir("/Volumes").into_iter().flatten().flatten() {
            // The system's own volume is a link here.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if let Ok(path) = entry.path().into_os_string().into_string() {
                    points.push(path);
                }
            }
        }
        points.into_iter().filter_map(drive).collect()
    }

    fn drive(path: String) -> Option<Drive> {
        let found = rustix::fs::statvfs(path.as_str()).ok()?;
        let told = Command::new("/usr/sbin/diskutil")
            .args(["info", "-plist", &path])
            .output()
            .ok()
            .filter(|told| told.status.success())?;
        let told = String::from_utf8_lossy(&told.stdout);
        let yes = |key| super::plist_value(&told, key) == Some("true");
        Some(Drive {
            label: super::plist_value(&told, "VolumeName").map(str::to_owned),
            volume: super::plist_value(&told, "VolumeUUID").map(str::to_owned),
            removable: yes("RemovableMediaOrExternalDevice"),
            system: path == "/",
            size: found.f_blocks.saturating_mul(found.f_frsize),
            free: found.f_bavail.saturating_mul(found.f_frsize),
            path,
        })
    }
}

/// Mount point and device of every file system of `mountinfo` that lies on a disk and is not the
/// system's own business.
#[cfg(any(target_os = "linux", test))]
fn mounts(mountinfo: &str) -> Vec<(String, String)> {
    // Spaces and the like are written as `\040`.
    let plain = |text: &str| {
        text.replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\")
    };
    let mut found: Vec<(String, String)> = mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let point = plain(before.split(' ').nth(4)?);
            let mut after = after.split(' ');
            let kind = after.next()?;
            let source = plain(after.next()?);
            // A FUSE file system names whatever device it likes; `fuseblk` has really one.
            let kept = kind != "fuse"
                && !kind.starts_with("fuse.")
                && source.starts_with("/dev/")
                && !source.starts_with("/dev/loop")
                && !["/boot", "/snap", "/var/snap"]
                    .iter()
                    .any(|own| point == *own || point.starts_with(&format!("{own}/")));
            kept.then_some((point, source))
        })
        .collect();
    // Of a device that is mounted twice the shorter way counts.
    found.sort_by_key(|(point, _)| point.len());
    found
}

/// The value of `key` in a property list of one level.
#[cfg(any(target_os = "macos", test))]
fn plist_value<'a>(plist: &'a str, key: &str) -> Option<&'a str> {
    let (_, after) = plist.split_once(&format!("<key>{key}</key>"))?;
    let after = after.trim_start();
    if after.starts_with("<true/>") {
        return Some("true");
    }
    if after.starts_with("<false/>") {
        return Some("false");
    }
    let (value, _) = after.strip_prefix("<string>")?.split_once("</string>")?;
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_are_those_of_disks_outside_the_systems_own() {
        let info = "\
22 1 8:2 / / rw - ext4 /dev/sda2 rw
23 22 0:20 / /proc rw - proc proc rw
24 22 8:1 / /boot/efi rw - vfat /dev/sda1 rw
25 22 8:17 / /media/anna/My\\040Stick rw shared:3 - vfat /dev/sdb1 rw
27 22 0:40 / /home/eve/a rw - fuse /dev/sdc1 rw
28 22 0:41 / /x rw - fuse.sshfs /dev/sdd1 rw
29 22 8:49 / /media/anna/Big rw - fuseblk /dev/sde1 rw
26 22 7:0 / /snap/core/1 ro - squashfs /dev/loop0 ro";
        let found = mounts(info);
        let points: Vec<_> = found.iter().map(|(point, _)| point.as_str()).collect();
        // A FUSE file system names whatever device it likes; `fuseblk` has one.
        assert_eq!(points, ["/", "/media/anna/Big", "/media/anna/My Stick"]);
    }

    #[test]
    fn a_property_list_is_read_by_its_keys() {
        let plist = "<dict>\n\t<key>VolumeName</key>\n\t<string>Stick</string>\n\t<key>Internal</key>\n\t<false/>\n</dict>";
        assert_eq!(plist_value(plist, "VolumeName"), Some("Stick"));
        assert_eq!(plist_value(plist, "Internal"), Some("false"));
        assert_eq!(plist_value(plist, "VolumeUUID"), None);
    }

    /// What the computer this runs on has; only asked, nothing is named in the output.
    #[test]
    fn the_drive_of_the_system_is_listed_with_its_volume() {
        let drives = list();
        let system = drives.iter().find(|drive| drive.system);
        // A container may have no disk of its own.
        if cfg!(not(target_os = "linux")) {
            let system = system.expect("the system lies on a drive");
            assert!(system.size > 0);
            let volume = system.volume.as_deref().expect("it has a volume");
            let again = list();
            let found = again
                .iter()
                .find(|drive| drive.volume.as_deref() == Some(volume));
            assert_eq!(found.map(|drive| &drive.path), Some(&system.path));
        }
    }
}
