//! Whole disks of this computer: listing them, reading one for an image and opening one to write
//! an image back ([`write`]). A disk is always found again by its [`DiskId`], never by the path it
//! had. Windows and Linux; elsewhere there are none.

use std::collections::HashMap;
use std::time::Duration;

use hangar_backup_protocol::disk::{
    clean_disk_text, find_disk, DiskId, DiskInfo, DiskRefusal, MAX_DISKS, MAX_DISK_MOUNTS,
    MAX_DISK_PARTITIONS,
};
use hangar_backup_protocol::{is_invisible, reason};

use crate::image::{is_being_read, Blocks};
use crate::shared::Said;

pub mod notes;
pub mod write;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    use super::*;

    pub fn list(_: Duration) -> Vec<DiskInfo> {
        Vec::new()
    }

    pub fn open_source(
        _: &DiskInfo,
        _: &dyn Fn() -> bool,
    ) -> Result<Box<dyn DiskSource>, DiskError> {
        Err(DiskError::Refused(DiskRefusal::Unsupported))
    }

    pub fn open_target(_: &DiskInfo) -> Result<Box<dyn write::Target>, DiskError> {
        Err(DiskError::Refused(DiskRefusal::Unsupported))
    }
}

#[derive(Debug, thiserror::Error)]
// Only Windows meets all of these.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum DiskError {
    #[error("the disk is not there, or there are two that cannot be told apart")]
    Missing,
    #[error("{}", refusal_text(*.0))]
    Refused(DiskRefusal),
    /// With the drive or partition that is locked.
    #[error("{0} is locked by BitLocker; unlock it first")]
    Locked(String),
    #[error("the partition table cannot be used: {0}")]
    Table(String),
    #[error("the disk cannot be handled: {0}")]
    Unsupported(String),
    #[error("something was written to the disk, or it was taken into use, while it was read")]
    Changed,
    #[error("the disk with this identity has another partition table than it had before")]
    Replaced,
    #[error("the disk cannot be opened: {0}")]
    Open(std::io::Error),
}

fn refusal_text(refusal: DiskRefusal) -> &'static str {
    match refusal {
        DiskRefusal::NoIdentity => "the disk has no serial number that tells it from others",
        DiskRefusal::InUse => "the disk is in use",
        DiskRefusal::System => "the disk holds the running system",
        DiskRefusal::ReadOnly => "the disk is write protected",
        DiskRefusal::Unsupported => "disks of this kind are not supported",
        DiskRefusal::EncryptedLocked => "a volume on the disk is locked by BitLocker",
        DiskRefusal::NoRights => "the agent needs administrator or root rights",
        DiskRefusal::PartitionTable => "the partition table of the disk is damaged",
    }
}

impl DiskError {
    pub fn said(&self, text: String) -> Said {
        let why = self.to_string();
        match self {
            Self::Missing | Self::Refused(DiskRefusal::NoIdentity) => {
                Said::new(reason::DISK_MISSING, text)
            }
            Self::Refused(DiskRefusal::InUse) => Said::new(reason::DISK_IN_USE, text),
            Self::Refused(DiskRefusal::System) => Said::new(reason::DISK_SYSTEM, text),
            Self::Refused(DiskRefusal::NoRights) => Said::new(reason::DISK_NO_RIGHTS, text),
            Self::Locked(what) => Said::about(reason::DISK_LOCKED, what.clone(), text),
            Self::Refused(DiskRefusal::EncryptedLocked) => Said::new(reason::DISK_LOCKED, text),
            Self::Table(_) | Self::Refused(DiskRefusal::PartitionTable) => {
                Said::about(reason::DISK_TABLE, why, text)
            }
            Self::Changed => Said::new(reason::DISK_CHANGED, text),
            Self::Replaced => Said::new(reason::DISK_REPLACED, text),
            _ => Said::about(reason::DISK_UNSUPPORTED, why, text),
        }
    }
}

/// An open disk as the source of an image.
pub trait DiskSource: Blocks {
    /// After the last block: whether what was read still belongs together.
    fn finish(&mut self) -> Result<(), DiskError>;

    /// What is in the image but may not be as it should, each with the drive it is about.
    fn warnings(&self) -> Vec<(String, Said)> {
        Vec::new()
    }
}

/// What the systems' lists have in common: disks that cannot be told apart are refused, and
/// everything stays within the limits of the wire.
fn settle(mut disks: Vec<DiskInfo>) -> Vec<DiskInfo> {
    let mut seen: HashMap<(String, u64), usize> = HashMap::new();
    for disk in &mut disks {
        disk.model = clean_disk_text(&disk.model);
        disk.id.serial = clean_disk_text(&disk.id.serial);
        disk.partitions.truncate(MAX_DISK_PARTITIONS);
        for partition in &mut disk.partitions {
            partition.mounts.truncate(MAX_DISK_MOUNTS);
            partition.file_system = partition.file_system.as_deref().map(clean_disk_text);
            // Only what is shown: a volume is opened and locked by the name the system has.
            for mount in &mut partition.mounts {
                mount.retain(|c| !is_invisible(c));
            }
        }
        *seen
            .entry((disk.id.serial.clone(), disk.id.bytes))
            .or_default() += 1;
    }
    for disk in &mut disks {
        if !disk.id.is_valid() || seen[&(disk.id.serial.clone(), disk.id.bytes)] > 1 {
            disk.no_backup = Some(DiskRefusal::NoIdentity);
            disk.no_restore = Some(DiskRefusal::NoIdentity);
        }
    }
    // Only now: a disk that is cut off may be the twin of one that stays.
    disks.truncate(MAX_DISKS);
    disks.retain(DiskInfo::is_valid);
    disks
}

/// How long one disk may take to answer before the list goes on without it.
const DISK_LIMIT: Duration = Duration::from_secs(5);

/// The disks of this computer. Only asked about, nothing on them is read.
pub fn list() -> Vec<DiskInfo> {
    settle(system::list(DISK_LIMIT))
}

fn found(id: &DiskId) -> Result<DiskInfo, DiskError> {
    let disks = list();
    find_disk(&disks, id).cloned().ok_or(DiskError::Missing)
}

/// The disk with this identity, opened to be read for an image. On the thread that reads it: a
/// shadow copy belongs to the thread that made it.
pub fn open_source(
    id: &DiskId,
    halted: &dyn Fn() -> bool,
) -> Result<(String, Box<dyn DiskSource>), DiskError> {
    let disk = found(id)?;
    if let Some(refusal) = disk.no_backup {
        return Err(DiskError::Refused(refusal));
    }
    let source = system::open_source(&disk, halted)?;
    Ok((disk.path, source))
}

/// The disk with this identity, locked for this program alone and opened to be written. Never the
/// disk of the running system, one in use, one that is being read, or one of `never` (the boot
/// stick names itself there).
pub fn open_target(id: &DiskId, never: &[DiskId]) -> Result<Box<dyn write::Target>, DiskError> {
    if never.contains(id) {
        return Err(DiskError::Refused(DiskRefusal::InUse));
    }
    let disk = found(id)?;
    if disk.system {
        return Err(DiskError::Refused(DiskRefusal::System));
    }
    if let Some(refusal) = disk.no_restore {
        return Err(DiskError::Refused(refusal));
    }
    if is_being_read(&disk.path) {
        return Err(DiskError::Refused(DiskRefusal::InUse));
    }
    system::open_target(&disk)
}

/// An open block device read and written past the cache of the system, in whole sectors through a
/// buffer that begins where the hardware wants it.
#[cfg(any(windows, target_os = "linux"))]
mod device {
    use std::fs::File;
    use std::io;

    /// What one request to the system moves at most.
    const BUFFER: usize = 1024 * 1024;
    /// No disk asks for more.
    const ALIGN: usize = 4096;

    pub struct Device {
        pub file: File,
        pub len: u64,
        pub sector: u32,
        memory: Vec<u8>,
    }

    impl Device {
        pub fn new(file: File, len: u64, sector: u32) -> Self {
            Self {
                file,
                len,
                sector,
                memory: vec![0; BUFFER + 2 * ALIGN],
            }
        }

        fn buffer(memory: &mut [u8]) -> &mut [u8] {
            let start = memory.as_ptr().align_offset(ALIGN);
            &mut memory[start..start + BUFFER + ALIGN]
        }

        /// Any place and length: the sectors around it are read and cut.
        pub fn read(&mut self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
            let sector = u64::from(self.sector);
            let mut done = 0;
            while done < bytes.len() {
                let position = at + done as u64;
                let start = position / sector * sector;
                let skip = (position - start) as usize;
                let want = (skip + bytes.len() - done).min(BUFFER);
                let whole = want.div_ceil(self.sector as usize) * self.sector as usize;
                let buffer = Self::buffer(&mut self.memory);
                let got = read_some(&self.file, &mut buffer[..whole], start)?;
                if got <= skip {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                let take = (got - skip).min(bytes.len() - done);
                bytes[done..done + take].copy_from_slice(&buffer[skip..skip + take]);
                done += take;
            }
            Ok(())
        }

        /// Whole sectors only.
        pub fn write(&mut self, at: u64, bytes: &[u8]) -> io::Result<()> {
            let sector = u64::from(self.sector);
            if !at.is_multiple_of(sector) || !(bytes.len() as u64).is_multiple_of(sector) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let mut position = at;
            for piece in bytes.chunks(BUFFER) {
                let buffer = Self::buffer(&mut self.memory);
                buffer[..piece.len()].copy_from_slice(piece);
                write_all(&self.file, &buffer[..piece.len()], position)?;
                position += piece.len() as u64;
            }
            Ok(())
        }
    }

    impl super::write::Target for Device {
        fn len(&self) -> u64 {
            self.len
        }

        fn sector(&self) -> u32 {
            self.sector
        }

        fn write_at(&mut self, at: u64, bytes: &[u8]) -> io::Result<()> {
            self.write(at, bytes)
        }

        fn read_at(&mut self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.read(at, bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.sync_all()
        }
    }

    impl crate::image::Blocks for Device {
        fn len(&self) -> u64 {
            self.len
        }

        fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, crate::image::SourceError> {
            let mut bytes = vec![0; len as usize];
            self.read(at, &mut bytes)
                .map_err(|error| crate::image::SourceError::Read { at, error })?;
            Ok(bytes)
        }
    }

    impl hangar_backup_disk::ReadAt for Device {
        fn len(&self) -> u64 {
            self.len
        }

        fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>> {
            let mut bytes = vec![0; len as usize];
            self.read(at, &mut bytes)?;
            Ok(bytes)
        }
    }

    fn read_some(file: &File, bytes: &mut [u8], at: u64) -> io::Result<usize> {
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(file, bytes, at);
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(file, bytes, at);
        read
    }

    fn write_all(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
        while !bytes.is_empty() {
            #[cfg(unix)]
            let wrote = std::os::unix::fs::FileExt::write_at(file, bytes, at)?;
            #[cfg(windows)]
            let wrote = std::os::windows::fs::FileExt::seek_write(file, bytes, at)?;
            if wrote == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[wrote..];
            at += wrote as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::disk::DiskList;

    use super::*;

    fn disk(serial: &str) -> DiskInfo {
        DiskInfo {
            path: "/dev/sdb".into(),
            model: "A\u{7}model ".into(),
            id: DiskId {
                serial: serial.into(),
                bytes: 1 << 30,
            },
            sector: 512,
            removable: false,
            system: false,
            partitions: Vec::new(),
            no_backup: None,
            no_restore: None,
        }
    }

    #[test]
    fn disks_without_an_identity_of_their_own_are_refused_both_ways() {
        let disks = settle(vec![disk("A"), disk("B"), disk("B"), disk("  ")]);
        assert_eq!(disks.len(), 4);
        assert_eq!(disks[0].no_backup, None);
        assert_eq!(disks[0].model, "Amodel");
        for disk in &disks[1..] {
            assert_eq!(disk.no_backup, Some(DiskRefusal::NoIdentity));
            assert_eq!(disk.no_restore, Some(DiskRefusal::NoIdentity));
        }
        assert!(DiskList { disks }.is_valid());
    }

    #[test]
    fn a_twin_behind_the_end_of_the_list_still_counts() {
        let mut many: Vec<DiskInfo> = (0..MAX_DISKS).map(|n| disk(&n.to_string())).collect();
        many.push(disk("0"));
        let disks = settle(many);
        assert_eq!(disks.len(), MAX_DISKS);
        assert_eq!(disks[0].no_restore, Some(DiskRefusal::NoIdentity));
    }

    #[test]
    fn nothing_hidden_in_a_text_of_a_disk_reaches_the_list() {
        let mut one = disk("S\u{202E}1");
        one.model = "Disk\u{202E} \u{200B}one".into();
        one.partitions = vec![hangar_backup_protocol::disk::DiskPartition {
            number: 1,
            offset: 0,
            bytes: 1,
            file_system: Some("ex\u{200B}t4".into()),
            mounts: vec!["/mnt/a\u{202E}b".into()],
        }];
        let disks = settle(vec![one, disk("S1")]);
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].model, "Disk one");
        assert_eq!(disks[0].partitions[0].file_system.as_deref(), Some("ext4"));
        assert_eq!(disks[0].partitions[0].mounts, ["/mnt/ab"]);
        // Twins once cleaned.
        assert_eq!(disks[1].no_restore, Some(DiskRefusal::NoIdentity));
    }

    #[test]
    fn a_disk_named_as_never_is_not_opened() {
        let id = disk("STICK").id;
        let never = [id.clone()];
        assert!(matches!(
            open_target(&id, &never),
            Err(DiskError::Refused(DiskRefusal::InUse))
        ));
    }

    /// The real list of the computer the tests run on. Asks only, opens nothing for reading; says
    /// no serial numbers.
    #[test]
    fn the_disks_of_this_computer_are_listed_within_the_limits() {
        let started = std::time::Instant::now();
        let disks = list();
        eprintln!(
            "MEASURED {} disks in {:?}, {} of the system",
            disks.len(),
            started.elapsed(),
            disks.iter().filter(|disk| disk.system).count()
        );
        for disk in &disks {
            eprintln!(
                "MEASURED sector {}, {} partitions, identity {}, backup {:?}, restore {:?}",
                disk.sector,
                disk.partitions.len(),
                disk.id.is_valid(),
                disk.no_backup,
                disk.no_restore
            );
            if disk.system {
                assert!(disk.no_restore.is_some());
            }
        }
        assert!(DiskList { disks }.is_valid());
        if cfg!(windows) {
            assert!(
                list().iter().any(|disk| disk.system),
                "Windows runs from a disk"
            );
        }
    }
}
