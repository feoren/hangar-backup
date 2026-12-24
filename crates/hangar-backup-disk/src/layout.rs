use std::collections::HashSet;
use std::io;

use crate::{crc32, le32, le64, ReadAt};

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
    #[error("the disk cannot be read: {0}")]
    Read(#[from] io::Error),
    #[error("the disk names a GUID partition table, which is damaged: {0}")]
    Gpt(&'static str),
    #[error("the disk has a protective master boot record and no GUID partition table behind it")]
    NoGpt,
    #[error("the partition table is damaged: {0}")]
    Mbr(&'static str),
}

pub(crate) const GPT_SIGNATURE: &[u8; 8] = b"EFI PART";
/// More than a disk has: the table of a disk that says more is not believed.
const MAX_ENTRIES: u32 = 4096;
const MAX_ENTRY_BYTES: u32 = 1024;
/// Logical partitions of an extended one; also the most boot records its chain may have.
const MAX_LOGICAL: usize = 128;
/// MBR types of a partition that holds further ones.
const EXTENDED: [u8; 3] = [0x05, 0x0F, 0x85];

/// EFI system partition `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`, as the bytes of a GUID on disk.
pub const EFI: [u8; 16] = guid(
    0xC12A_7328,
    0xF81F,
    0x11D2,
    [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B],
);
/// Microsoft reserved `E3C9E316-0B5C-4DB8-817D-F92DF00215AE`.
pub const MSR: [u8; 16] = guid(
    0xE3C9_E316,
    0x0B5C,
    0x4DB8,
    [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE],
);
/// Basic data `EBD0A0A2-B9E5-4433-87C0-68B6B72699C7`.
pub const BASIC: [u8; 16] = guid(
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

impl Layout {
    /// The partition table of a disk, or `None` for something that has none (a volume, a file of
    /// data): that is read as it is. A table that is there and wrong is an error, never a guess.
    pub fn read<R: ReadAt + ?Sized>(disk: &mut R) -> Result<Option<Self>, LayoutError> {
        Self::read_with_sector(disk, None)
    }

    /// As [`Layout::read`] with the sector size of the device, 512 or 4096, where it is known. A
    /// master boot record does not say it: without it, 4096 is only taken when the file systems of
    /// the partitions say so.
    pub fn read_with_sector<R: ReadAt + ?Sized>(
        disk: &mut R,
        sector: Option<u32>,
    ) -> Result<Option<Self>, LayoutError> {
        let len = disk.len();
        if len < 1024 {
            return Ok(None);
        }
        let first = disk.read_at(0, 512)?;
        for size in [512u32, 4096] {
            if sector.is_none_or(|known| known == size) && len >= u64::from(size) * 2 {
                let header = disk.read_at(u64::from(size), 512)?;
                if header.starts_with(GPT_SIGNATURE) {
                    return Self::gpt(disk, size, &header).map(Some);
                }
            }
        }
        if first[510] != 0x55 || first[511] != 0xAA {
            return Ok(None);
        }
        Self::mbr(disk, &first, sector)
    }

    fn gpt<R: ReadAt + ?Sized>(
        disk: &mut R,
        sector: u32,
        header: &[u8],
    ) -> Result<Self, LayoutError> {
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

    fn mbr<R: ReadAt + ?Sized>(
        disk: &mut R,
        first: &[u8],
        sector: Option<u32>,
    ) -> Result<Option<Self>, LayoutError> {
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
        let sector = match sector {
            Some(4096) => 4096,
            Some(_) => 512,
            None => sector_of_mbr(disk, entries)?,
        };
        let ss = u64::from(sector);
        let sectors = disk.len() / ss;
        let mut partitions = Vec::new();
        let mut extended: Option<(u64, u64)> = None;
        for (index, entry) in entries.chunks(16).enumerate() {
            let (kind, start, count) = record(entry);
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
            if EXTENDED.contains(&kind) {
                if extended.replace((start, count)).is_some() {
                    return Err(LayoutError::Mbr("there are two extended partitions"));
                }
                continue;
            }
            partitions.push(mbr_partition(
                index as u32 + 1,
                kind,
                start * ss,
                count * ss,
            ));
        }
        if let Some((start, count)) = extended {
            let end = start + count;
            let covers = |partition: &Partition| {
                partition.offset < end * ss && partition.offset + partition.len > start * ss
            };
            if partitions.iter().any(covers) {
                return Err(LayoutError::Mbr("two partitions share sectors"));
            }
            logical(disk, sector, start, end, &mut partitions)?;
        }
        finish(disk, sector, Style::Mbr, partitions).map(Some)
    }
}

/// Type, first sector and number of sectors of an entry of a boot record.
fn record(entry: &[u8]) -> (u8, u64, u64) {
    (
        entry[4],
        u64::from(le32(entry, 8)),
        u64::from(le32(entry, 12)),
    )
}

fn mbr_partition(number: u32, kind: u8, offset: u64, len: u64) -> Partition {
    Partition {
        number,
        offset,
        len,
        kind: if kind == 0x07 {
            Kind::Data
        } else {
            Kind::Other
        },
        ntfs: false,
    }
}

/// The logical partitions: a chain of boot records, each naming one partition relative to itself
/// and the next record relative to the extended partition. The chain may be made to loop.
fn logical<R: ReadAt + ?Sized>(
    disk: &mut R,
    sector: u32,
    start: u64,
    end: u64,
    partitions: &mut Vec<Partition>,
) -> Result<(), LayoutError> {
    let ss = u64::from(sector);
    let mut records = HashSet::new();
    let mut at = start;
    let mut number = 5;
    loop {
        if records.len() == MAX_LOGICAL || !records.insert(at) {
            return Err(LayoutError::Mbr(
                "the chain of logical partitions has no end",
            ));
        }
        let bytes = disk.read_at(at * ss, 512)?;
        if bytes[510] != 0x55 || bytes[511] != 0xAA {
            return Err(LayoutError::Mbr("a logical partition has no boot record"));
        }
        let (kind, first, count) = record(&bytes[446..462]);
        // An empty record is what is left of a deleted first logical partition.
        if kind != 0 && count != 0 {
            if first == 0 || at + first + count > end {
                return Err(LayoutError::Mbr(
                    "a logical partition lies outside the extended one",
                ));
            }
            partitions.push(mbr_partition(number, kind, (at + first) * ss, count * ss));
            number += 1;
        }
        let (kind, next, count) = record(&bytes[462..478]);
        if kind == 0 || count == 0 {
            break;
        }
        if !EXTENDED.contains(&kind) || start + next >= end {
            return Err(LayoutError::Mbr(
                "the chain of logical partitions is broken",
            ));
        }
        at = start + next;
    }
    // A record inside a partition would be read and written as that partition's.
    let inside = |at: &u64| {
        partitions
            .iter()
            .any(|p| p.offset <= at * ss && at * ss < p.offset + p.len)
    };
    if records.iter().any(inside) {
        return Err(LayoutError::Mbr("a boot record lies inside a partition"));
    }
    Ok(())
}

/// The sector size a file system's first sector names, if these are its bytes.
fn file_system_sector(boot: &[u8]) -> Option<u32> {
    if boot[510] != 0x55 || boot[511] != 0xAA {
        return None;
    }
    if &boot[3..11] == b"EXFAT   " {
        return matches!(boot[108], 9 | 12).then(|| 1 << boot[108]);
    }
    let known = &boot[3..11] == b"NTFS    " || &boot[82..87] == b"FAT32" || &boot[54..57] == b"FAT";
    let size = u32::from(u16::from_le_bytes([boot[11], boot[12]]));
    (known && matches!(size, 512 | 4096)).then_some(size)
}

/// 4096 when a partition begins with a file system of such sectors where 4096 puts it, and none
/// begins with one where 512 puts it; 512 otherwise.
fn sector_of_mbr<R: ReadAt + ?Sized>(disk: &mut R, entries: &[u8]) -> Result<u32, LayoutError> {
    let len = disk.len();
    let mut large = false;
    for entry in entries.chunks(16) {
        let (kind, start, _) = record(entry);
        if kind == 0 || start == 0 {
            continue;
        }
        for size in [512u32, 4096] {
            let at = start * u64::from(size);
            if at + 512 <= len && file_system_sector(&disk.read_at(at, 512)?) == Some(size) {
                if size == 512 {
                    return Ok(512);
                }
                large = true;
            }
        }
    }
    Ok(if large { 4096 } else { 512 })
}

/// The same for both tables: no overlap, and the first sector of each tells whether it is NTFS.
fn finish<R: ReadAt + ?Sized>(
    disk: &mut R,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{gpt_disk, ntfs_boot, Memory};

    const SECTOR: u64 = 512;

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
                            bytes[at + 4] = [0x05, 0x07, 0x83][(next() % 3) as usize];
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
                    // In order, without overlap and inside the disk.
                    let mut at = 512;
                    for partition in &layout.partitions {
                        assert!(partition.offset >= at && partition.len > 0, "{layout:?}");
                        at = partition.offset + partition.len;
                    }
                    assert!(at <= len, "{layout:?}");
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

    /// Puts an entry into the boot record at `record` (in sectors of `ss` bytes).
    fn put(
        disk: &mut [u8],
        ss: usize,
        record: usize,
        slot: usize,
        kind: u8,
        start: u32,
        count: u32,
    ) {
        let base = record * ss;
        disk[base + 510] = 0x55;
        disk[base + 511] = 0xAA;
        let at = base + 446 + slot * 16;
        disk[at + 4] = kind;
        disk[at + 8..at + 12].copy_from_slice(&start.to_le_bytes());
        disk[at + 12..at + 16].copy_from_slice(&count.to_le_bytes());
    }

    fn extended_disk() -> Vec<u8> {
        let mut disk = vec![0u8; 4096 * 512];
        put(&mut disk, 512, 0, 0, 0x07, 63, 100);
        put(&mut disk, 512, 0, 1, 0x0F, 1000, 2000);
        put(&mut disk, 512, 1000, 0, 0x07, 63, 100);
        put(&mut disk, 512, 1000, 1, 0x05, 500, 600);
        put(&mut disk, 512, 1500, 0, 0x83, 63, 200);
        disk
    }

    fn read(disk: Vec<u8>) -> Result<Option<Layout>, LayoutError> {
        Layout::read(&mut Memory::new(disk))
    }

    fn places(layout: &Layout) -> Vec<(u32, u64, u64)> {
        let ss = u64::from(layout.sector);
        layout
            .partitions
            .iter()
            .map(|p| (p.number, p.offset / ss, p.len / ss))
            .collect()
    }

    #[test]
    fn logical_partitions_are_followed_and_numbered_from_five() {
        let layout = read(extended_disk()).unwrap().unwrap();
        assert_eq!(
            places(&layout),
            [(1, 63, 100), (5, 1063, 100), (6, 1563, 200)]
        );
        // An emptied first record of the chain.
        let mut disk = extended_disk();
        disk[1000 * 512 + 446..1000 * 512 + 462].fill(0);
        let layout = read(disk).unwrap().unwrap();
        assert_eq!(places(&layout), [(1, 63, 100), (5, 1563, 200)]);
    }

    #[test]
    fn a_chain_that_loops_or_leaves_the_extended_partition_is_an_error() {
        type Change = fn(&mut Vec<u8>);
        let wrong: [(&str, Change); 6] = [
            ("back to the start", |d| put(d, 512, 1500, 1, 0x05, 0, 1)),
            ("to itself", |d| put(d, 512, 1500, 1, 0x05, 500, 1)),
            ("past the end", |d| put(d, 512, 1500, 1, 0x05, 2000, 1)),
            ("logical too long", |d| put(d, 512, 1500, 0, 0x83, 63, 9000)),
            ("no record", |d| d[1500 * 512 + 510] = 0),
            ("record in a partition", |d| {
                put(d, 512, 1000, 0, 0x07, 63, 600)
            }),
        ];
        for (name, change) in wrong {
            let mut disk = extended_disk();
            change(&mut disk);
            let error = read(disk).unwrap_err();
            assert!(matches!(error, LayoutError::Mbr(_)), "{name}: {error}");
        }
    }

    #[test]
    fn a_master_boot_record_of_4096_byte_sectors_is_told_by_its_file_system_or_by_the_device() {
        let mut disk = vec![0u8; 600 * 4096];
        put(&mut disk, 4096, 0, 0, 0x07, 256, 300);
        let at = 256 * 4096;
        disk[at + 3..at + 11].copy_from_slice(b"NTFS    ");
        disk[at + 11..at + 13].copy_from_slice(&4096u16.to_le_bytes());
        disk[at + 510] = 0x55;
        disk[at + 511] = 0xAA;
        let layout = read(disk.clone()).unwrap().unwrap();
        assert_eq!(
            (layout.sector, places(&layout)),
            (4096, vec![(1, 256, 300)])
        );
        assert!(layout.partitions[0].ntfs);
        // Nothing to tell by: only the device knows.
        disk[at..at + 512].fill(0);
        assert_eq!(read(disk.clone()).unwrap().unwrap().sector, 512);
        let known = Layout::read_with_sector(&mut Memory::new(disk), Some(4096));
        assert_eq!(known.unwrap().unwrap().sector, 4096);
    }
}
