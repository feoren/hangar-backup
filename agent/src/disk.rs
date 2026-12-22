//! The parts of a whole disk image that need no operating system call (ADR 0005, slice 2a): the
//! partition table read from the bytes of the disk itself, the plan of which part of the disk is
//! read from where, and the free clusters of a volume left out.
//!
//! The image of a disk stays what it is in slice 1: every byte of the disk, in order, in blocks of
//! 1 MiB. Nothing here changes that. What this adds is where the bytes of a block may come from:
//! the partition table, the EFI system partition, the reserved partition and the space between
//! partitions are read from the disk as it is; an NTFS volume is read from a second source (a
//! shadow copy, which is consistent while the live volume is not), and a block that holds only
//! free clusters of that volume is stored as zeros without reading it. Restoring the image writes
//! the whole disk again, so the table comes back with it.
//!
//! The partition table is read from the bytes and not asked of the system
//! (`IOCTL_DISK_GET_DRIVE_LAYOUT_EX`): it is the same on every system, it can be tested on a file,
//! and it is checked here the way a restore would depend on it: the checksums, the bounds, no
//! overlap.

use crate::image::{Blocks, SourceError};

/// How a disk names its partitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Gpt,
    Mbr,
}

/// What a partition is for, as far as the plan needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The EFI system partition. Cannot be part of a shadow copy: read from the disk as it is.
    Efi,
    /// Microsoft reserved partition, nothing to read from a volume.
    Reserved,
    /// A partition with a file system of its own, or whatever the table calls data.
    Data,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    /// As the table counts them, from 1.
    pub number: u32,
    pub offset: u64,
    pub len: u64,
    pub kind: Kind,
    /// The first sector says NTFS. Only such a partition is read from a volume.
    pub ntfs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub style: Style,
    pub sector: u32,
    pub partitions: Vec<Partition>,
}

#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    #[error(transparent)]
    Read(#[from] SourceError),
    #[error("the disk names a GUID partition table, which is damaged: {0}")]
    Gpt(&'static str),
    #[error("the disk has a protective master boot record and no GUID partition table behind it")]
    NoGpt,
    #[error("the partition table is damaged: {0}")]
    Mbr(&'static str),
}

const GPT_SIGNATURE: &[u8; 8] = b"EFI PART";
/// More than a disk has: the table of a disk that says more is not believed.
const MAX_ENTRIES: u32 = 4096;
const MAX_ENTRY_BYTES: u32 = 1024;

/// EFI system partition `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`, as the bytes of a GUID on disk.
const EFI: [u8; 16] = guid(
    0xC12A_7328,
    0xF81F,
    0x11D2,
    [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B],
);
/// Microsoft reserved `E3C9E316-0B5C-4DB8-817D-F92DF00215AE`.
const MSR: [u8; 16] = guid(
    0xE3C9_E316,
    0x0B5C,
    0x4DB8,
    [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE],
);
/// Basic data `EBD0A0A2-B9E5-4433-87C0-68B6B72699C7`.
const BASIC: [u8; 16] = guid(
    0xEBD0_A0A2,
    0xB9E5,
    0x4433,
    [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7],
);

/// A GUID in the mixed byte order the table stores it in.
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

/// CRC-32 as the table uses it (IEEE, reflected).
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (!(crc & 1)).wrapping_add(1));
        }
    }
    !crc
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    let mut eight = [0u8; 8];
    eight.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(eight)
}

impl Layout {
    /// The partition table of a disk, or `None` for something that has none (a volume, a file of
    /// data): that is read as it is. A table that is there and wrong is an error, never a guess.
    pub fn read(disk: &mut dyn Blocks) -> Result<Option<Self>, LayoutError> {
        let len = disk.len();
        if len < 1024 {
            return Ok(None);
        }
        let first = disk.read_at(0, 512)?;
        for sector in [512u32, 4096] {
            if len >= u64::from(sector) * 2 {
                let header = disk.read_at(u64::from(sector), 512)?;
                if header.starts_with(GPT_SIGNATURE) {
                    return Self::gpt(disk, sector, &header).map(Some);
                }
            }
        }
        if first[510] != 0x55 || first[511] != 0xAA {
            return Ok(None);
        }
        Self::mbr(disk, &first)
    }

    fn gpt(disk: &mut dyn Blocks, sector: u32, header: &[u8]) -> Result<Self, LayoutError> {
        let ss = u64::from(sector);
        let size = le32(header, 12) as usize;
        if !(92..=512).contains(&size) {
            return Err(LayoutError::Gpt("the header has a size no header has"));
        }
        let mut copy = header[..size].to_vec();
        let stored = le32(&copy, 16);
        copy[16..20].fill(0);
        if crc32(&copy) != stored {
            return Err(LayoutError::Gpt("the checksum of the header is wrong"));
        }
        if le64(header, 24) != 1 {
            return Err(LayoutError::Gpt("the header is not the one at sector 1"));
        }
        let (first_usable, last_usable) = (le64(header, 40), le64(header, 48));
        let (entries_at, count, entry_bytes) =
            (le64(header, 72), le32(header, 80), le32(header, 84));
        let sectors = disk.len() / ss;
        if first_usable > last_usable || last_usable >= sectors {
            return Err(LayoutError::Gpt("the usable sectors lie outside the disk"));
        }
        if count == 0
            || count > MAX_ENTRIES
            || !(128..=MAX_ENTRY_BYTES).contains(&entry_bytes)
            || entry_bytes % 8 != 0
        {
            return Err(LayoutError::Gpt(
                "the list of partitions has a form none has",
            ));
        }
        let list_bytes = u64::from(count) * u64::from(entry_bytes);
        let list_start = entries_at.checked_mul(ss).ok_or(LayoutError::Gpt(
            "the list of partitions lies outside the disk",
        ))?;
        if list_start.saturating_add(list_bytes) > disk.len() {
            return Err(LayoutError::Gpt(
                "the list of partitions lies outside the disk",
            ));
        }
        // Record, header and list are no partition's: a partition that covered them would be read
        // from its volume, and the table restored with the volume's bytes in its place. Neither
        // product overflows, both lie inside the disk (checked above).
        let (usable_start, usable_end) = (first_usable * ss, (last_usable + 1) * ss);
        if first_usable < 2
            || entries_at < 2
            || (list_start < usable_end && list_start + list_bytes > usable_start)
        {
            return Err(LayoutError::Gpt(
                "the usable sectors cover the table itself",
            ));
        }
        let list = disk.read_at(list_start, list_bytes as u32)?;
        if crc32(&list) != le32(header, 88) {
            return Err(LayoutError::Gpt(
                "the checksum of the list of partitions is wrong",
            ));
        }
        let mut partitions = Vec::new();
        for (index, entry) in list.chunks(entry_bytes as usize).enumerate() {
            let kind = &entry[..16];
            if kind.iter().all(|byte| *byte == 0) {
                continue;
            }
            let (first, last) = (le64(entry, 32), le64(entry, 40));
            if first > last || first < first_usable || last > last_usable {
                return Err(LayoutError::Gpt(
                    "a partition lies outside the usable sectors",
                ));
            }
            let kind = match kind {
                kind if kind == EFI => Kind::Efi,
                kind if kind == MSR => Kind::Reserved,
                kind if kind == BASIC => Kind::Data,
                _ => Kind::Other,
            };
            partitions.push(Partition {
                number: index as u32 + 1,
                offset: first * ss,
                len: (last - first + 1) * ss,
                kind,
                ntfs: false,
            });
        }
        finish(disk, sector, Style::Gpt, partitions)
    }

    fn mbr(disk: &mut dyn Blocks, first: &[u8]) -> Result<Option<Self>, LayoutError> {
        // A file system's own first sector ends with the same two bytes; its "entries" are code.
        let name = &first[3..11];
        if [
            &b"NTFS    "[..],
            b"EXFAT   ",
            b"MSDOS5.0",
            b"MSWIN4.1",
            b"-FVE-FS-",
        ]
        .contains(&name)
            || &first[82..87] == b"FAT32"
            || &first[54..59] == b"FAT12"
            || &first[54..59] == b"FAT16"
        {
            return Ok(None);
        }
        let entries = &first[446..510];
        if entries
            .chunks(16)
            .any(|entry| !matches!(entry[0], 0x00 | 0x80))
        {
            return Ok(None);
        }
        let sectors = disk.len() / 512;
        let mut partitions = Vec::new();
        for (index, entry) in entries.chunks(16).enumerate() {
            let (kind, start, count) = (
                entry[4],
                u64::from(le32(entry, 8)),
                u64::from(le32(entry, 12)),
            );
            if kind == 0 {
                continue;
            }
            if kind == 0xEE {
                return Err(LayoutError::NoGpt);
            }
            // Sector 0 is the record itself.
            if count == 0 || start == 0 || start + count > sectors {
                return Err(LayoutError::Mbr("a partition lies outside the disk"));
            }
            partitions.push(Partition {
                number: index as u32 + 1,
                offset: start * 512,
                len: count * 512,
                kind: if kind == 0x07 {
                    Kind::Data
                } else {
                    Kind::Other
                },
                ntfs: false,
            });
        }
        finish(disk, 512, Style::Mbr, partitions).map(Some)
    }
}

/// The same for both tables: no overlap, and the first sector of each tells whether it is NTFS.
fn finish(
    disk: &mut dyn Blocks,
    sector: u32,
    style: Style,
    mut partitions: Vec<Partition>,
) -> Result<Layout, LayoutError> {
    partitions.sort_by_key(|partition| partition.offset);
    let mut end = 0;
    for partition in &mut partitions {
        let message = "two partitions share sectors";
        if partition.offset < end {
            return Err(match style {
                Style::Gpt => LayoutError::Gpt(message),
                Style::Mbr => LayoutError::Mbr(message),
            });
        }
        end = partition.offset + partition.len;
        if partition.kind == Kind::Data && partition.len >= 512 {
            let boot = disk.read_at(partition.offset, 512)?;
            partition.ntfs = boot[3..11] == *b"NTFS    ";
        }
    }
    Ok(Layout {
        style,
        sector,
        partitions,
    })
}

/// A stretch of the disk and where it is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extent {
    pub offset: u64,
    pub len: u64,
    /// The partition (by its number) whose volume it is read from, or the disk as it is.
    pub volume: Option<u32>,
}

/// Cuts the disk into stretches that together are all of it: an NTFS partition is read from its
/// volume, everything else from the disk. Without a table the disk is one stretch.
pub fn plan(layout: Option<&Layout>, disk_len: u64) -> Vec<Extent> {
    let mut extents = Vec::new();
    let mut at = 0;
    let mut push = |offset: u64, len: u64, volume: Option<u32>| {
        if len > 0 {
            extents.push(Extent {
                offset,
                len,
                volume,
            });
        }
    };
    for partition in layout
        .map(|layout| &layout.partitions[..])
        .unwrap_or_default()
    {
        // A layout from `Layout::read` is sorted and without overlap; one made by hand may not be,
        // and then the plan does not add up, which `Composite` reports as an error, never a panic.
        push(at, partition.offset.saturating_sub(at), None);
        let volume = (partition.ntfs && partition.kind == Kind::Data).then_some(partition.number);
        push(partition.offset, partition.len, volume);
        at = partition.offset.saturating_add(partition.len);
    }
    push(at, disk_len.saturating_sub(at), None);
    extents
}

/// Which clusters of a volume are in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clusters {
    pub cluster_bytes: u64,
    pub count: u64,
    /// One bit per cluster, the lowest bit of the first byte first, a set bit is a used cluster.
    pub used: Vec<u8>,
}

impl Clusters {
    /// Whether every cluster that the bytes `at..at + len` touch is free. A cluster the map does not
    /// know is not free: it is read.
    pub fn is_free(&self, at: u64, len: u32) -> bool {
        if self.cluster_bytes == 0 || len == 0 {
            return false;
        }
        let first = at / self.cluster_bytes;
        let last = (at + u64::from(len) - 1) / self.cluster_bytes;
        if last >= self.count || (last / 8) as usize >= self.used.len() {
            return false;
        }
        (first..=last).all(|cluster| self.used[(cluster / 8) as usize] >> (cluster % 8) & 1 == 0)
    }
}

/// A volume that leaves its free clusters unread.
pub struct Used<B> {
    pub volume: B,
    pub clusters: Clusters,
}

impl<B: Blocks> Blocks for Used<B> {
    fn len(&self) -> u64 {
        self.volume.len()
    }

    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        self.volume.read_at(at, len)
    }

    fn is_free(&mut self, at: u64, len: u32) -> bool {
        self.clusters.is_free(at, len)
    }
}

/// The disk, read from the stretches of a plan. A stretch with a volume is read from it; where the
/// volume is shorter than its partition (or has none), from the disk.
pub struct Composite {
    disk: Box<dyn Blocks + Send>,
    extents: Vec<Extent>,
    volumes: Vec<(u32, Box<dyn Blocks + Send>)>,
}

impl Composite {
    pub fn new(
        disk: Box<dyn Blocks + Send>,
        extents: Vec<Extent>,
        volumes: Vec<(u32, Box<dyn Blocks + Send>)>,
    ) -> Self {
        Self {
            disk,
            extents,
            volumes,
        }
    }

    fn volume_of(&mut self, extent: &Extent) -> Option<&mut Box<dyn Blocks + Send>> {
        let number = extent.volume?;
        self.volumes
            .iter_mut()
            .find(|(known, _)| *known == number)
            .map(|(_, volume)| volume)
    }
}

impl Blocks for Composite {
    fn len(&self) -> u64 {
        self.disk.len()
    }

    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        let end = at + u64::from(len);
        let mut bytes = Vec::with_capacity(len as usize);
        let mut position = at;
        let extents = self.extents.clone();
        for extent in extents
            .iter()
            .filter(|extent| extent.offset < end && extent.offset + extent.len > at)
        {
            let stop = end.min(extent.offset + extent.len);
            while position < stop {
                let inside = position - extent.offset;
                // What the volume has of this stretch; the rest, at the end of a partition, is the
                // disk's own.
                let from_volume = match self.volume_of(extent) {
                    Some(volume) if inside < volume.len() => {
                        Some(volume.len().min(extent.len) - inside)
                    }
                    _ => None,
                };
                let piece = match from_volume {
                    Some(available) => available.min(stop - position),
                    None => stop - position,
                };
                let piece_len = u32::try_from(piece).unwrap_or(len);
                let got = match from_volume {
                    Some(_) => match self.volume_of(extent) {
                        Some(volume) => volume.read_at(inside, piece_len)?,
                        None => self.disk.read_at(position, piece_len)?,
                    },
                    None => self.disk.read_at(position, piece_len)?,
                };
                bytes.extend(got);
                position += piece;
            }
        }
        if bytes.len() != len as usize {
            return Err(SourceError::Short { at });
        }
        Ok(bytes)
    }

    fn is_free(&mut self, at: u64, len: u32) -> bool {
        let end = at + u64::from(len);
        let Some(extent) = self
            .extents
            .iter()
            .find(|extent| extent.offset <= at && end <= extent.offset + extent.len)
            .cloned()
        else {
            return false;
        };
        match self.volume_of(&extent) {
            // Only what the volume itself covers: past its end the disk is what counts.
            Some(volume) if end - extent.offset <= volume.len() => {
                volume.is_free(at - extent.offset, len)
            }
            _ => false,
        }
    }
}

/// The used clusters of an open NTFS volume, as the system tells them (`FSCTL_GET_VOLUME_BITMAP`).
/// Out of date as soon as the volume is written to, so it is only meant for the device of a shadow
/// copy, which does not change. [UNVERIFIED] there: the documentation does not say that the control
/// code works on the device of a shadow copy.
#[cfg(windows)]
pub fn volume_clusters(volume: &std::fs::File) -> std::io::Result<Clusters> {
    use std::os::windows::io::AsRawHandle as _;
    use std::ptr;
    use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
    use windows_sys::Win32::System::Ioctl::{
        FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_GET_VOLUME_BITMAP, NTFS_VOLUME_DATA_BUFFER,
        STARTING_LCN_INPUT_BUFFER,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    // SAFETY: all-zero is a valid value of this plain struct of numbers.
    let mut data: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    let mut returned = 0u32;
    // SAFETY: the handle is open as long as `volume` lives, and the call writes at most the size
    // of `data` into it.
    let done = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            FSCTL_GET_NTFS_VOLUME_DATA,
            ptr::null(),
            0,
            (&raw mut data).cast(),
            size_of::<NTFS_VOLUME_DATA_BUFFER>() as u32,
            &raw mut returned,
            ptr::null_mut(),
        )
    };
    if done == 0 {
        let error = std::io::Error::last_os_error();
        return Err(std::io::Error::new(
            error.kind(),
            format!("volume data: {error}"),
        ));
    }
    let cluster_bytes = u64::from(data.BytesPerCluster);
    let count = u64::try_from(data.TotalClusters).map_err(|_| std::io::ErrorKind::InvalidData)?;
    if cluster_bytes == 0 || count == 0 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut used = Vec::with_capacity(count.div_ceil(8) as usize);
    // The answer may be cut short; it begins at the cluster asked for, rounded down to eight.
    const HEADER: usize = 16;
    let mut answer = vec![0u8; HEADER + (1 << 20)];
    while (used.len() as u64) * 8 < count {
        let start = STARTING_LCN_INPUT_BUFFER {
            StartingLcn: (used.len() as i64) * 8,
        };
        // SAFETY: as above; the input is read for its stated size, the output written for its.
        let done = unsafe {
            DeviceIoControl(
                volume.as_raw_handle(),
                FSCTL_GET_VOLUME_BITMAP,
                (&raw const start).cast(),
                size_of::<STARTING_LCN_INPUT_BUFFER>() as u32,
                answer.as_mut_ptr().cast(),
                answer.len() as u32,
                &raw mut returned,
                ptr::null_mut(),
            )
        };
        let more = done == 0
            && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_MORE_DATA as i32);
        if done == 0 && !more {
            let error = std::io::Error::last_os_error();
            return Err(std::io::Error::new(
                error.kind(),
                format!("bitmap: {error}"),
            ));
        }
        let got = (returned as usize).saturating_sub(HEADER);
        if got == 0 {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        used.extend_from_slice(&answer[HEADER..HEADER + got]);
    }
    used.truncate(count.div_ceil(8) as usize);
    Ok(Clusters {
        cluster_bytes,
        count,
        used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk in memory that counts what is read from it.
    pub struct Memory {
        pub bytes: Vec<u8>,
        pub reads: Vec<(u64, u32)>,
    }

    impl Memory {
        pub fn new(bytes: Vec<u8>) -> Self {
            Self {
                bytes,
                reads: Vec::new(),
            }
        }
    }

    impl Blocks for Memory {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }

        fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
            self.reads.push((at, len));
            let end = (at + u64::from(len)) as usize;
            self.bytes
                .get(at as usize..end)
                .map(<[u8]>::to_vec)
                .ok_or(SourceError::Short { at })
        }
    }

    const SECTOR: u64 = 512;

    /// A GPT disk of `sectors` sectors with the partitions `(type, first, last)`, built as a disk
    /// firmware would read it: protective MBR, header at sector 1, 128 entries from sector 2, the
    /// backup at the end.
    pub fn gpt_disk(sectors: u64, partitions: &[([u8; 16], u64, u64)]) -> Vec<u8> {
        let mut disk = vec![0u8; (sectors * SECTOR) as usize];
        disk[450] = 0xEE;
        disk[510] = 0x55;
        disk[511] = 0xAA;
        let mut list = vec![0u8; 128 * 128];
        for (index, (kind, first, last)) in partitions.iter().enumerate() {
            let entry = &mut list[index * 128..(index + 1) * 128];
            entry[..16].copy_from_slice(kind);
            entry[16] = index as u8 + 1;
            entry[32..40].copy_from_slice(&first.to_le_bytes());
            entry[40..48].copy_from_slice(&last.to_le_bytes());
        }
        let mut header = vec![0u8; 92];
        header[..8].copy_from_slice(GPT_SIGNATURE);
        header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        header[12..16].copy_from_slice(&92u32.to_le_bytes());
        header[24..32].copy_from_slice(&1u64.to_le_bytes());
        header[32..40].copy_from_slice(&(sectors - 1).to_le_bytes());
        header[40..48].copy_from_slice(&34u64.to_le_bytes());
        header[48..56].copy_from_slice(&(sectors - 34).to_le_bytes());
        header[72..80].copy_from_slice(&2u64.to_le_bytes());
        header[80..84].copy_from_slice(&128u32.to_le_bytes());
        header[84..88].copy_from_slice(&128u32.to_le_bytes());
        header[88..92].copy_from_slice(&crc32(&list).to_le_bytes());
        let sum = crc32(&header);
        header[16..20].copy_from_slice(&sum.to_le_bytes());
        disk[512..512 + 92].copy_from_slice(&header);
        disk[1024..1024 + list.len()].copy_from_slice(&list);
        disk
    }

    pub fn ntfs_boot(disk: &mut [u8], sector: u64) {
        let at = (sector * SECTOR) as usize;
        disk[at + 3..at + 11].copy_from_slice(b"NTFS    ");
    }

    #[test]
    fn the_checksum_is_the_one_of_the_table() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_gpt_disk_is_read_with_its_partitions() {
        let mut bytes = gpt_disk(
            4096,
            &[
                (EFI, 34, 233),
                (MSR, 234, 433),
                (BASIC, 434, 3000),
                (BASIC, 3001, 4000),
            ],
        );
        ntfs_boot(&mut bytes, 434);
        let mut disk = Memory::new(bytes);
        let layout = Layout::read(&mut disk).unwrap().unwrap();
        assert_eq!((layout.style, layout.sector), (Style::Gpt, 512));
        let seen: Vec<_> = layout
            .partitions
            .iter()
            .map(|p| (p.number, p.offset / 512, p.len / 512, p.kind, p.ntfs))
            .collect();
        assert_eq!(
            seen,
            [
                (1, 34, 200, Kind::Efi, false),
                (2, 234, 200, Kind::Reserved, false),
                (3, 434, 2567, Kind::Data, true),
                // Data, but not NTFS: read from the disk.
                (4, 3001, 1000, Kind::Data, false),
            ]
        );
    }

    #[test]
    fn a_table_that_is_wrong_is_an_error_and_never_a_guess() {
        let good = gpt_disk(4096, &[(BASIC, 34, 1000)]);
        type Damage = fn(&mut Vec<u8>);
        let wrong: [(&str, Damage); 3] = [
            ("header", |d| d[512 + 40] ^= 1),
            ("list", |d| d[1024 + 33] ^= 1),
            // The checksum of the header covers its own place, so this fails there first.
            ("place of the header", |d| d[512 + 24] = 2),
        ];
        for (name, change) in wrong {
            let mut bytes = good.clone();
            change(&mut bytes);
            let error = Layout::read(&mut Memory::new(bytes)).unwrap_err();
            assert!(matches!(error, LayoutError::Gpt(_)), "{name}: {error}");
        }
        // Outside the disk, and two partitions on the same sectors (checksums made right again).
        for list in [
            vec![(BASIC, 34, 5000)],
            vec![(BASIC, 34, 1000), (BASIC, 900, 2000)],
            vec![(BASIC, 1000, 34)],
        ] {
            let error = Layout::read(&mut Memory::new(gpt_disk(4096, &list))).unwrap_err();
            assert!(matches!(error, LayoutError::Gpt(_)), "{list:?}: {error}");
        }
        // A protective record and no table.
        let mut bytes = vec![0u8; 4096 * 512];
        bytes[450] = 0xEE;
        bytes[510] = 0x55;
        bytes[511] = 0xAA;
        let error = Layout::read(&mut Memory::new(bytes)).unwrap_err();
        assert!(matches!(error, LayoutError::NoGpt));
    }

    #[test]
    fn a_master_boot_record_is_read_and_a_volume_or_data_has_no_table() {
        let mut bytes = vec![0u8; 4096 * 512];
        bytes[510] = 0x55;
        bytes[511] = 0xAA;
        let mut put = |slot: usize, status: u8, kind: u8, start: u32, count: u32| {
            let at = 446 + slot * 16;
            bytes[at] = status;
            bytes[at + 4] = kind;
            bytes[at + 8..at + 12].copy_from_slice(&start.to_le_bytes());
            bytes[at + 12..at + 16].copy_from_slice(&count.to_le_bytes());
        };
        put(0, 0x80, 0x07, 2048, 1000);
        put(1, 0x00, 0x83, 3048, 500);
        ntfs_boot(&mut bytes, 2048);
        let layout = Layout::read(&mut Memory::new(bytes.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(layout.style, Style::Mbr);
        let seen: Vec<_> = layout
            .partitions
            .iter()
            .map(|p| (p.number, p.offset / 512, p.ntfs))
            .collect();
        assert_eq!(seen, [(1, 2048, true), (2, 3048, false)]);

        // Past the end of the disk.
        let mut wrong = bytes.clone();
        wrong[446 + 12..446 + 16].copy_from_slice(&9_999_999u32.to_le_bytes());
        let error = Layout::read(&mut Memory::new(wrong)).unwrap_err();
        assert!(matches!(error, LayoutError::Mbr(_)));

        // The first sector of a volume ends the same way, and is no table.
        let mut volume = vec![0u8; 4096 * 512];
        volume[510] = 0x55;
        volume[511] = 0xAA;
        ntfs_boot(&mut volume, 0);
        volume[446] = 0xFF;
        assert!(Layout::read(&mut Memory::new(volume)).unwrap().is_none());
        assert!(Layout::read(&mut Memory::new(vec![7u8; 4096 * 512]))
            .unwrap()
            .is_none());
        assert!(Layout::read(&mut Memory::new(vec![0u8; 100]))
            .unwrap()
            .is_none());
    }

    #[test]
    fn the_plan_covers_the_whole_disk_and_reads_only_ntfs_from_a_volume() {
        let mut bytes = gpt_disk(4096, &[(EFI, 34, 233), (BASIC, 434, 3000)]);
        ntfs_boot(&mut bytes, 434);
        let mut disk = Memory::new(bytes);
        let layout = Layout::read(&mut disk).unwrap().unwrap();
        let extents = plan(Some(&layout), disk.len());
        let seen: Vec<_> = extents
            .iter()
            .map(|e| (e.offset / 512, e.len / 512, e.volume))
            .collect();
        assert_eq!(
            seen,
            [
                (0, 34, None),
                (34, 200, None),
                (234, 200, None),
                (434, 2567, Some(2)),
                (3001, 1095, None)
            ]
        );
        assert_eq!(extents.iter().map(|e| e.len).sum::<u64>(), disk.len());
        assert_eq!(
            plan(None, 1000),
            [Extent {
                offset: 0,
                len: 1000,
                volume: None
            }]
        );
    }

    #[test]
    fn a_cluster_is_free_only_when_every_cluster_of_the_range_is() {
        // Clusters of 4 KiB: 0 and 9 used, the rest of the first 16 free.
        let map = Clusters {
            cluster_bytes: 4096,
            count: 16,
            used: vec![0b0000_0001, 0b0000_0010],
        };
        assert!(map.is_free(4096, 4096));
        assert!(map.is_free(4096, 8 * 4096));
        assert!(!map.is_free(0, 1));
        assert!(!map.is_free(4095, 2));
        assert!(!map.is_free(8 * 4096, 2 * 4096));
        // Not known to the map: not free.
        assert!(!map.is_free(15 * 4096, 2 * 4096));
        assert!(!map.is_free(100 * 4096, 4096));
        assert!(!map.is_free(0, 0));
    }

    /// The disk with its NTFS volume in the middle, a "shadow copy" of the volume that holds
    /// other bytes, and what is read where.
    #[test]
    fn a_volume_is_read_from_its_shadow_the_rest_from_the_disk_and_free_space_not_at_all() {
        let mut bytes = gpt_disk(4096, &[(EFI, 34, 233), (BASIC, 434, 3000)]);
        // The live volume holds what it held at some time before; the EFI partition is as it is.
        for byte in &mut bytes[434 * 512..3001 * 512] {
            *byte = 0xAA;
        }
        ntfs_boot(&mut bytes, 434);
        bytes[34 * 512] = 0xE1;
        let mut disk = Memory::new(bytes);
        let layout = Layout::read(&mut disk).unwrap().unwrap();
        let extents = plan(Some(&layout), disk.len());
        let disk_len = disk.len();

        // The shadow copy is shorter than the partition by 10 sectors and has two used clusters
        // (of 4 sectors) at its start and in the middle.
        let volume_len = 2557 * 512;
        let mut shadow = vec![0xBBu8; volume_len];
        shadow[..3].copy_from_slice(b"\xEB\x52\x90");
        let clusters = Clusters {
            cluster_bytes: 2048,
            count: volume_len as u64 / 2048,
            used: {
                let mut used = vec![0u8; (volume_len / 2048).div_ceil(8)];
                used[0] |= 1;
                used[20 / 8] |= 1 << (20 % 8);
                used
            },
        };
        let shadow = Used {
            volume: Memory::new(shadow),
            clusters,
        };
        let mut composite = Composite::new(Box::new(disk), extents, vec![(2, Box::new(shadow))]);
        assert_eq!(composite.len(), disk_len);

        // A block over the EFI partition: the disk.
        let efi = composite.read_at(34 * 512, 512).unwrap();
        assert_eq!(efi[0], 0xE1);
        // Over the start of the volume: the shadow, and the table before it from the disk.
        let across = composite.read_at(433 * 512, 1024).unwrap();
        assert!(across[..512].iter().all(|byte| *byte == 0));
        assert_eq!(&across[512..515], b"\xEB\x52\x90");
        assert_eq!(across[600], 0xBB);
        // Over the end of the volume: the shadow up to its end, the rest of the partition from the disk.
        let tail = composite
            .read_at(434 * 512 + volume_len as u64 - 512, 2048)
            .unwrap();
        assert_eq!(tail[0], 0xBB);
        assert_eq!(tail[511], 0xBB);
        assert_eq!(tail[512], 0xAA);
        assert_eq!(tail[2047], 0xAA);

        // Free: a range of free clusters inside the volume; used ones, the volume's tail, the
        // disk's own parts and what spans two stretches are read.
        let volume = 434 * 512;
        assert!(composite.is_free(volume + 2048, 2048));
        assert!(composite.is_free(volume + 3 * 2048, 10 * 2048));
        assert!(!composite.is_free(volume, 2048));
        assert!(!composite.is_free(volume + 20 * 2048, 2048));
        assert!(!composite.is_free(34 * 512, 512));
        assert!(!composite.is_free(volume - 512, 1024));
        assert!(!composite.is_free(volume + volume_len as u64 - 1024, 2048));
    }

    /// Sets the checksums of a GPT disk right again after its header or list was changed, as far
    /// as the header still says where the list is.
    fn reseal(disk: &mut [u8]) {
        let header = 512;
        let size = match le32(disk, header + 12) as usize {
            size @ 92..=512 => size,
            _ => 92,
        };
        let (at, count, entry) = (
            le64(disk, header + 72),
            u64::from(le32(disk, header + 80)),
            u64::from(le32(disk, header + 84)),
        );
        let start = at.saturating_mul(SECTOR);
        let end = start.saturating_add(count.saturating_mul(entry));
        if end <= disk.len() as u64 {
            let sum = crc32(&disk[start as usize..end as usize]);
            disk[header + 88..header + 92].copy_from_slice(&sum.to_le_bytes());
        }
        disk[header + 16..header + 20].fill(0);
        let sum = crc32(&disk[header..header + size]);
        disk[header + 16..header + 20].copy_from_slice(&sum.to_le_bytes());
    }

    #[test]
    fn a_table_that_its_own_partitions_cover_is_an_error() {
        let good = gpt_disk(4096, &[(BASIC, 34, 1000)]);
        // First usable sector 1 (the header), 0 (the record), 10 (inside the list), the list at
        // the header's place.
        for (field, value) in [(40, 1u64), (40, 0), (40, 10), (72, 1)] {
            let mut bytes = good.clone();
            bytes[512 + field..512 + field + 8].copy_from_slice(&value.to_le_bytes());
            reseal(&mut bytes);
            let error = Layout::read(&mut Memory::new(bytes)).unwrap_err();
            assert!(
                matches!(error, LayoutError::Gpt(_)),
                "{field}={value}: {error}"
            );
        }
        // A partition of a master boot record that begins at the record itself.
        let mut bytes = vec![0u8; 4096 * 512];
        bytes[510] = 0x55;
        bytes[511] = 0xAA;
        bytes[446 + 4] = 0x07;
        bytes[446 + 12..446 + 16].copy_from_slice(&100u32.to_le_bytes());
        let error = Layout::read(&mut Memory::new(bytes)).unwrap_err();
        assert!(matches!(error, LayoutError::Mbr(_)), "{error}");
    }

    /// Random bytes, and a good table with random values in its fields and the checksums made
    /// right again so that the parser gets past them: never a panic, and whatever is accepted
    /// is a plan that covers the disk once, in order.
    #[test]
    fn random_and_damaged_tables_never_panic_and_never_give_a_wrong_plan() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let good = gpt_disk(256, &[(EFI, 34, 100), (BASIC, 101, 200)]);
        let (mut accepted, mut refused, mut none) = (0, 0, 0);
        for round in 0..3000 {
            let mut bytes = good.clone();
            match round % 3 {
                0 => bytes.iter_mut().for_each(|byte| *byte = next() as u8),
                1 => {
                    for _ in 0..1 + next() % 3 {
                        let field = [12usize, 24, 40, 48, 72, 80, 84][(next() % 7) as usize];
                        let value = match next() % 3 {
                            0 => next(),
                            1 => next() % 300,
                            _ => next() % 5000,
                        };
                        let width = if field >= 80 || field == 12 { 4 } else { 8 };
                        let at = 512 + field;
                        bytes[at..at + width].copy_from_slice(&value.to_le_bytes()[..width]);
                    }
                    // And an entry with random bounds.
                    let entry = 1024 + (next() % 4) as usize * 128;
                    bytes[entry + 32..entry + 40].copy_from_slice(&(next() % 300).to_le_bytes());
                    bytes[entry + 40..entry + 48].copy_from_slice(&(next() % 300).to_le_bytes());
                    reseal(&mut bytes);
                }
                _ => {
                    bytes[512..520].fill(0);
                    for byte in &mut bytes[446..510] {
                        *byte = next() as u8;
                    }
                    for slot in 0..4 {
                        let at = 446 + slot * 16;
                        bytes[at] = if next() % 2 == 0 { 0x80 } else { 0 };
                        if next() % 2 == 0 {
                            let start = (next() % 300) as u32;
                            let count = (next() % 300) as u32;
                            bytes[at + 8..at + 12].copy_from_slice(&start.to_le_bytes());
                            bytes[at + 12..at + 16].copy_from_slice(&count.to_le_bytes());
                        }
                    }
                }
            }
            let len = bytes.len() as u64;
            match Layout::read(&mut Memory::new(bytes)) {
                Ok(Some(layout)) => {
                    accepted += 1;
                    let extents = plan(Some(&layout), len);
                    let mut at = 0;
                    for extent in &extents {
                        assert_eq!(extent.offset, at, "{layout:?}");
                        assert!(extent.len > 0);
                        at += extent.len;
                    }
                    assert_eq!(at, len, "{layout:?}");
                    for partition in &layout.partitions {
                        assert!(partition.offset >= 512 && partition.len > 0, "{layout:?}");
                    }
                }
                Ok(None) => none += 1,
                Err(_) => refused += 1,
            }
        }
        // The rounds reached every way out, so the parser was really driven.
        assert!(
            accepted > 0 && refused > 0 && none > 0,
            "{accepted} {refused} {none}"
        );
    }

    /// A volume that cannot be read.
    struct Broken(u64);

    impl Blocks for Broken {
        fn len(&self) -> u64 {
            self.0
        }

        fn read_at(&mut self, at: u64, _: u32) -> Result<Vec<u8>, SourceError> {
            Err(SourceError::Read {
                at,
                error: std::io::ErrorKind::Other.into(),
            })
        }
    }

    #[test]
    fn a_volume_that_cannot_be_read_is_an_error_and_not_read_from_the_disk_instead() {
        let mut bytes = gpt_disk(4096, &[(BASIC, 434, 3000)]);
        ntfs_boot(&mut bytes, 434);
        let mut disk = Memory::new(bytes);
        let layout = Layout::read(&mut disk).unwrap().unwrap();
        let extents = plan(Some(&layout), disk.len());
        let volume: Box<dyn Blocks + Send> = Box::new(Broken(2567 * 512));
        let mut composite = Composite::new(Box::new(disk), extents, vec![(1, volume)]);
        assert!(composite.read_at(0, 512).is_ok());
        assert!(matches!(
            composite.read_at(433 * 512, 1024),
            Err(SourceError::Read { .. })
        ));
        assert!(!composite.is_free(434 * 512, 512));
    }

    /// The ADR's open question for a live volume, as far as this machine lets it be asked: the
    /// system volume opened for reading (`GENERIC_READ`), which needs an administrator. Opened for
    /// its attributes only, `FSCTL_GET_NTFS_VOLUME_DATA` is refused (error 1, tried 2026-12-22), so
    /// that is no way around it.
    #[cfg(windows)]
    #[test]
    fn the_system_tells_the_used_clusters_of_a_live_volume() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let opened = std::fs::OpenOptions::new()
            .access_mode(0x8000_0000)
            .share_mode(7)
            .open(r"\\.\C:");
        let Ok(volume) = opened else {
            assert!(
                !crate::testutil::vss_required(),
                "the volume must be readable here"
            );
            eprintln!("SKIPPED, the volume cannot be opened here");
            return;
        };
        match volume_clusters(&volume) {
            Ok(map) => {
                eprintln!(
                    "MEASURED live C: {} clusters of {} bytes",
                    map.count, map.cluster_bytes
                );
                assert!(map.cluster_bytes.is_power_of_two());
                assert_eq!(map.used.len() as u64, map.count.div_ceil(8));
                // A system volume is not empty and not full.
                let used: u32 = map.used.iter().map(|byte| byte.count_ones()).sum();
                assert!(used > 0 && u64::from(used) < map.count);
            }
            Err(error) => {
                assert!(!crate::testutil::vss_required(), "{error}");
                eprintln!("SKIPPED, the bitmap cannot be asked here: {error}");
            }
        }
    }
}
