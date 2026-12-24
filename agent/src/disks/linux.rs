//! Disks of Linux: what `/sys`, `/proc` and the database of udev say, without starting another
//! program and without opening a disk for the list. A disk is read or written only while nothing
//! of it is in use, held with `O_EXCL`, which also keeps it from being mounted meanwhile.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek as _, SeekFrom};
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hangar_backup_protocol::disk::{DiskId, DiskInfo, DiskPartition, DiskRefusal};

use super::device::Device;
use super::write::Target;
use super::{DiskError, DiskSource};
use crate::image::{Blocks, SourceError};

/// Mount points that make a disk the one of the running system; the last is that of the boot
/// stick's own medium.
const SYSTEM_MOUNTS: [&str; 6] = [
    "/",
    "/usr",
    "/boot",
    "/boot/efi",
    "/efi",
    "/run/live/medium",
];
/// How often a disk that is read is looked at again.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// `BLKRRPART`: read the partition table again.
const REREAD_TABLE: libc::Ioctl = 0x125F;

pub fn list(_: Duration) -> Vec<DiskInfo> {
    let root = rustix::process::geteuid().is_root();
    list_in(Path::new("/"), root)
}

fn text(path: PathBuf) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn number(path: PathBuf) -> Option<u64> {
    text(path)?.parse().ok()
}

/// The names in a folder.
fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// What the system has mounted, swaps on and holds, by the names of block devices.
#[derive(Default)]
struct Use {
    /// Device name to its mount points and file system.
    mounts: HashMap<String, (Vec<String>, String)>,
    /// Swapped on, or a member of a mounted btrfs.
    busy: HashSet<String>,
}

/// Spaces and the like are written as `\040` in `mountinfo` and `swaps`.
fn plain(text: &str) -> String {
    text.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// A table of `/proc`. As bytes: one name that is no UTF-8 must not hide all the others.
fn table(path: PathBuf) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
}

/// An error when what is in use cannot be told.
fn usage(root: &Path) -> io::Result<Use> {
    let block = root.join("sys/class/block");
    // `major:minor` to the name of the device.
    let by_number: HashMap<String, String> = names(&block)
        .into_iter()
        .filter_map(|name| Some((text(block.join(&name).join("dev"))?, name)))
        .collect();
    // The name a path under /dev stands for.
    let named = |source: &str| {
        let real = fs::canonicalize(source).unwrap_or_else(|_| source.into());
        let name = real.file_name().and_then(|name| name.to_str());
        name.map(str::to_owned)
    };
    let mut found = Use::default();
    let mounts = table(root.join("proc/self/mountinfo"))?;
    for line in mounts.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        let mut before = before.split(' ').skip(2);
        let (Some(dev), Some(point)) = (before.next(), before.nth(1)) else {
            continue;
        };
        let mut after = after.split(' ');
        let (Some(kind), Some(source)) = (after.next(), after.next()) else {
            continue;
        };
        // By the number, and by the name for file systems that give a number of their own.
        let by_source = source.starts_with("/dev/").then(|| named(&plain(source)));
        let mut on: Vec<String> = by_number.get(dev).cloned().into_iter().collect();
        on.extend(by_source.flatten().filter(|name| !on.contains(name)));
        for name in on {
            let entry = found.mounts.entry(name).or_default();
            entry.0.push(plain(point));
            entry.1 = kind.to_owned();
        }
    }
    let swaps = match table(root.join("proc/swaps")) {
        // A kernel without swap has no such table.
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        swaps => swaps?,
    };
    for line in swaps.lines().skip(1) {
        if let Some(source) = line.split_whitespace().next() {
            found.busy.extend(named(&plain(source)));
        }
    }
    let btrfs = root.join("sys/fs/btrfs");
    for file_system in names(&btrfs) {
        found
            .busy
            .extend(names(&btrfs.join(file_system).join("devices")));
    }
    Ok(found)
}

/// The device and everything built upon it: the mapped and RAID devices that hold it.
fn closure(root: &Path, name: &str, into: &mut Vec<String>) {
    if into.iter().any(|known| known == name) || into.len() > 1024 {
        return;
    }
    into.push(name.to_owned());
    for holder in names(&root.join("sys/class/block").join(name).join("holders")) {
        closure(root, &holder, into);
    }
}

/// What udev noted about a device.
fn udev(root: &Path, dev: &str, key: &str) -> Option<String> {
    let data = fs::read_to_string(root.join("run/udev/data").join(format!("b{dev}"))).ok()?;
    let prefix = format!("E:{key}=");
    data.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .map(str::to_owned)
}

fn serial(root: &Path, disk: &Path) -> Option<String> {
    let direct = text(disk.join("serial")).or_else(|| text(disk.join("device/serial")));
    if direct.is_some() {
        return direct;
    }
    // SCSI and SATA: the page with the unit serial number; four bytes of header.
    if let Ok(page) = fs::read(disk.join("device/vpd_pg80")) {
        if page.len() > 4 && page[1] == 0x80 {
            let len = usize::from(u16::from_be_bytes([page[2], page[3]]));
            let end = page.len().min(4 + len);
            let serial = String::from_utf8_lossy(&page[4..end]);
            let serial = serial.trim_matches(|c: char| c.is_whitespace() || c == '\0');
            if !serial.is_empty() {
                return Some(serial.to_owned());
            }
        }
    }
    // USB: the serial number of the device the disk hangs on.
    let real = fs::canonicalize(disk).ok()?;
    let usb = real
        .ancestors()
        .take_while(|at| at.starts_with(fs::canonicalize(root.join("sys")).unwrap_or_default()))
        .find(|at| at.join("idVendor").is_file());
    usb.and_then(|at| text(at.join("serial")))
        .or_else(|| text(disk.join("device/wwid")))
        .or_else(|| text(disk.join("wwid")))
}

/// Only disks with hardware behind them: no loop, RAM, mapped or RAID devices and no optical
/// drives.
fn is_disk(disk: &Path) -> bool {
    disk.join("device").exists() && number(disk.join("device/type")) != Some(5)
}

fn list_in(root: &Path, has_rights: bool) -> Vec<DiskInfo> {
    let used = usage(root);
    let unknown = used.is_err();
    let used = used.unwrap_or_default();
    let block = root.join("sys/block");
    let mut disks = Vec::new();
    for name in names(&block) {
        let at = block.join(&name);
        if !is_disk(&at) {
            continue;
        }
        let sector = number(at.join("queue/logical_block_size")).unwrap_or(512);
        // Sizes in sysfs count units of 512 bytes, whatever the sector.
        let bytes = number(at.join("size")).unwrap_or(0).saturating_mul(512);
        let (Ok(sector), false) = (u32::try_from(sector), bytes == 0) else {
            continue;
        };
        let mut holding = Vec::new();
        let mut in_use = false;
        // Everything this disk is part of: itself, its partitions and what is built on them.
        closure(root, &name, &mut holding);
        let mut partitions = Vec::new();
        for part in names(&at) {
            let folder = at.join(&part);
            let Some(index) = number(folder.join("partition")) else {
                continue;
            };
            let dev = text(folder.join("dev")).unwrap_or_default();
            let mut above = Vec::new();
            closure(root, &part, &mut above);
            in_use |= above.len() > 1;
            holding.extend(above);
            let mounted = used.mounts.get(&part);
            partitions.push(DiskPartition {
                number: u32::try_from(index).unwrap_or(0),
                offset: number(folder.join("start"))
                    .unwrap_or(0)
                    .saturating_mul(512),
                bytes: number(folder.join("size")).unwrap_or(0).saturating_mul(512),
                file_system: udev(root, &dev, "ID_FS_TYPE")
                    .or_else(|| mounted.map(|(_, kind)| kind.clone())),
                mounts: mounted
                    .map(|(points, _)| points.clone())
                    .unwrap_or_default(),
            });
        }
        partitions.sort_by_key(|partition| partition.offset);
        in_use |= !names(&root.join("sys/class/block").join(&name).join("holders")).is_empty();
        in_use |= holding
            .iter()
            .any(|held| used.busy.contains(held) || used.mounts.contains_key(held));
        let system = holding.iter().any(|held| {
            let points = used.mounts.get(held).map(|(points, _)| points);
            points.is_some_and(|points| {
                points
                    .iter()
                    .any(|point| SYSTEM_MOUNTS.contains(&point.as_str()))
            })
        });
        let read_only = number(at.join("ro")) == Some(1);
        let usb = fs::canonicalize(&at).is_ok_and(|real| {
            real.components().any(|part| {
                let part = part.as_os_str().to_str();
                part.is_some_and(|part| part.starts_with("usb"))
            })
        });
        let both = if !has_rights {
            Some(DiskRefusal::NoRights)
        } else if !matches!(sector, 512 | 4096) {
            Some(DiskRefusal::Unsupported)
        } else if system {
            Some(DiskRefusal::System)
        } else if in_use || unknown {
            Some(DiskRefusal::InUse)
        } else {
            None
        };
        disks.push(DiskInfo {
            path: format!("/dev/{}", name.replace('!', "/")),
            model: text(at.join("device/model"))
                .or_else(|| text(at.join("device/name")))
                .unwrap_or_default(),
            id: DiskId {
                serial: serial(root, &at).unwrap_or_default(),
                bytes,
            },
            sector: if sector == 4096 { 4096 } else { 512 },
            removable: usb || number(at.join("removable")) == Some(1),
            system,
            partitions,
            no_backup: both,
            no_restore: both.or(read_only.then_some(DiskRefusal::ReadOnly)),
        });
    }
    disks
}

/// The name of the disk as `/sys/block` has it.
fn sys_name(disk: &DiskInfo) -> String {
    disk.path.trim_start_matches("/dev/").replace('/', "!")
}

/// Opens the disk for this program alone and past the cache, and makes sure it is the disk that
/// was listed and still not in use.
fn hold(disk: &DiskInfo, write: bool) -> Result<File, DiskError> {
    let opened = OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(libc::O_EXCL | libc::O_DIRECT | libc::O_NOCTTY)
        .open(&disk.path);
    let mut file = opened.map_err(|error| match error.raw_os_error() {
        Some(libc::EBUSY) => DiskError::Refused(DiskRefusal::InUse),
        _ => DiskError::Open(error),
    })?;
    // Looked at again with the disk held: the name may lead elsewhere by now.
    let again = super::list();
    let now = again.iter().find(|now| now.path == disk.path);
    let now = now
        .filter(|now| now.id == disk.id)
        .ok_or(DiskError::Missing)?;
    let refused = if write { now.no_restore } else { now.no_backup };
    if let Some(refusal) = refused {
        return Err(DiskError::Refused(refusal));
    }
    let dev = file.metadata().map_err(DiskError::Open)?.rdev();
    let number = format!("{}:{}", libc::major(dev), libc::minor(dev));
    let listed = text(Path::new("/sys/block").join(sys_name(disk)).join("dev"));
    let size = file.seek(SeekFrom::End(0)).map_err(DiskError::Open)?;
    if listed.as_deref() != Some(number.as_str()) || size != disk.id.bytes {
        return Err(DiskError::Missing);
    }
    Ok(file)
}

/// Sectors written to the disk since it was found, over all its partitions. An error when the
/// system cannot tell: a write during the reading would go unnoticed.
fn written(root: &Path, name: &str) -> Result<u64, DiskError> {
    let disk = root.join("sys/block").join(name);
    if number(disk.join("queue/iostats")) == Some(0) {
        let text = "the system counts no writes for this disk (queue/iostats is 0)";
        return Err(DiskError::Unsupported(text.to_owned()));
    }
    let stat = text(disk.join("stat"));
    let count = stat.and_then(|stat| stat.split_whitespace().nth(6)?.parse().ok());
    count.ok_or_else(|| DiskError::Unsupported("the writes to the disk cannot be read".to_owned()))
}

struct LinuxSource {
    device: Device,
    name: String,
    id: DiskId,
    written: u64,
    looked: Instant,
}

impl LinuxSource {
    fn unchanged(&self) -> Result<(), DiskError> {
        let disks = super::list();
        let now = disks.iter().find(|disk| disk.id == self.id);
        let free = now.is_some_and(|disk| disk.no_backup.is_none());
        match free && written(Path::new("/"), &self.name)? == self.written {
            true => Ok(()),
            false => Err(DiskError::Changed),
        }
    }
}

impl Blocks for LinuxSource {
    fn len(&self) -> u64 {
        self.device.len
    }

    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        // Ends a run early; the end of the run looks once more.
        if self.looked.elapsed() >= LOOK_EVERY {
            self.looked = Instant::now();
            self.unchanged().map_err(|error| SourceError::Read {
                at,
                error: io::Error::other(error.to_string()),
            })?;
        }
        Blocks::read_at(&mut self.device, at, len)
    }

    fn sector(&self) -> Option<u32> {
        Some(self.device.sector)
    }
}

impl DiskSource for LinuxSource {
    fn finish(&mut self) -> Result<(), DiskError> {
        self.unchanged()
    }
}

pub fn open_source(
    disk: &DiskInfo,
    _: &dyn Fn() -> bool,
) -> Result<Box<dyn DiskSource>, DiskError> {
    // What still waits in a cache is on the disk before it is read past the cache.
    rustix::fs::sync();
    let file = hold(disk, false)?;
    let name = sys_name(disk);
    Ok(Box::new(LinuxSource {
        device: Device::new(file, disk.id.bytes, disk.sector),
        written: written(Path::new("/"), &name)?,
        name,
        id: disk.id.clone(),
        looked: Instant::now(),
    }))
}

struct LinuxTarget(Device);

impl Target for LinuxTarget {
    fn len(&self) -> u64 {
        self.0.len
    }

    fn sector(&self) -> u32 {
        self.0.sector
    }

    fn write_at(&mut self, at: u64, bytes: &[u8]) -> io::Result<()> {
        self.0.write(at, bytes)
    }

    fn read_at(&mut self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.0.read(at, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.file.sync_all()
    }

    fn table_changed(&mut self) -> io::Result<()> {
        // SAFETY: the request takes no argument, and the handle is open for as long as the device.
        let done = unsafe { libc::ioctl(self.0.file.as_raw_fd(), REREAD_TABLE) };
        match done {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

pub fn open_target(disk: &DiskInfo) -> Result<Box<dyn Target>, DiskError> {
    let file = hold(disk, true)?;
    Ok(Box::new(LinuxTarget(Device::new(
        file,
        disk.id.bytes,
        disk.sector,
    ))))
}

#[cfg(test)]
mod machine;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// A small `/sys` and `/proc` with a system disk on LVM, a mounted stick, a swapped and a free
    /// disk, and a loop device.
    fn computer(dir: &Path) {
        let put = |path: &str, content: &str| {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        let block = |name: &str, dev: &str, extra: &[(&str, &str)]| {
            for folder in ["sys/block", "sys/class/block"] {
                put(&format!("{folder}/{name}/dev"), dev);
                put(&format!("{folder}/{name}/size"), "2048");
                for (file, content) in extra {
                    put(&format!("{folder}/{name}/{file}"), content);
                }
            }
        };
        let part = |disk: &str, name: &str, dev: &str, index: &str| {
            for folder in [
                format!("sys/block/{disk}/{name}"),
                format!("sys/class/block/{name}"),
            ] {
                put(&format!("{folder}/dev"), dev);
                put(&format!("{folder}/partition"), index);
                put(&format!("{folder}/start"), "64");
                put(&format!("{folder}/size"), "128");
            }
        };
        let hardware = |serial: &'static str| [("device/type", "0"), ("device/serial", serial)];
        block("sda", "8:0", &hardware("SYS"));
        part("sda", "sda1", "8:1", "1");
        put("sys/class/block/sda1/holders/dm-0/x", "");
        block("dm-0", "253:0", &[]);
        block("sdb", "8:16", &hardware("STICK"));
        part("sdb", "sdb1", "8:17", "1");
        block("sdc", "8:32", &hardware("SWAP"));
        block("sdd", "8:48", &hardware("FREE"));
        part("sdd", "sdd1", "8:49", "1");
        block("sr0", "11:0", &[("device/type", "5")]);
        block("loop0", "7:0", &[]);
        put("run/udev/data/b8:49", "E:ID_FS_TYPE=ext4\n");
        put(
            "proc/self/mountinfo",
            "20 1 253:0 / / rw - ext4 /dev/mapper/root rw\n\
             21 20 8:17 / /media/My\\040Stick rw - vfat /dev/sdb1 rw\n",
        );
        put(
            "proc/swaps",
            "Filename Type Size Used Priority\n/dev/sdc partition 1 0 -2\n",
        );
    }

    #[test]
    fn a_table_of_mounts_that_cannot_be_read_refuses_every_disk() {
        let dir = TempDir::new("disks-mounts");
        computer(dir.path());
        let mounts = dir.path().join("proc/self/mountinfo");
        // A name that is no UTF-8 changes nothing.
        let mut content = fs::read(&mounts).unwrap();
        content.extend_from_slice(b"22 20 8:49 / /media/\xff rw - ext4 /dev/sdd1 rw\n");
        fs::write(&mounts, content).unwrap();
        let disks = list_in(dir.path(), true);
        assert!(disks[0].system);
        assert_eq!(disks[3].no_backup, Some(DiskRefusal::InUse));
        fs::remove_file(&mounts).unwrap();
        assert!(list_in(dir.path(), true)
            .iter()
            .all(|disk| disk.no_restore.is_some()));
    }

    #[test]
    fn a_disk_mounted_as_efi_holds_the_system() {
        let dir = TempDir::new("disks-efi");
        computer(dir.path());
        let mounts = dir.path().join("proc/self/mountinfo");
        fs::write(mounts, "20 1 8:49 / /efi rw - vfat /dev/sdd1 rw\n").unwrap();
        assert!(list_in(dir.path(), true)[3].system);
    }

    #[test]
    fn writes_that_cannot_be_counted_are_no_count() {
        let dir = TempDir::new("disks-stat");
        computer(dir.path());
        assert!(written(dir.path(), "sdd").is_err());
        let disk = dir.path().join("sys/block/sdd");
        fs::write(disk.join("stat"), "1 0 8 0 2 0 16 0\n").unwrap();
        assert_eq!(written(dir.path(), "sdd").unwrap(), 16);
        fs::create_dir_all(disk.join("queue")).unwrap();
        fs::write(disk.join("queue/iostats"), "0\n").unwrap();
        assert!(written(dir.path(), "sdd").is_err());
    }

    #[test]
    fn what_is_in_use_and_what_holds_the_system_is_told_apart() {
        let dir = TempDir::new("disks-sysfs");
        computer(dir.path());
        let disks = list_in(dir.path(), true);
        let seen: Vec<_> = disks
            .iter()
            .map(|disk| (disk.id.serial.as_str(), disk.system, disk.no_backup))
            .collect();
        assert_eq!(
            seen,
            [
                ("SYS", true, Some(DiskRefusal::System)),
                ("STICK", false, Some(DiskRefusal::InUse)),
                ("SWAP", false, Some(DiskRefusal::InUse)),
                ("FREE", false, None),
            ]
        );
        assert_eq!(disks[1].partitions[0].mounts, ["/media/My Stick"]);
        assert_eq!(disks[3].partitions[0].file_system.as_deref(), Some("ext4"));
        assert_eq!(disks[3].partitions[0].offset, 64 * 512);
        assert!(list_in(dir.path(), false)
            .iter()
            .all(|disk| disk.no_restore == Some(DiskRefusal::NoRights)));
    }
}
