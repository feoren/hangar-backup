//! Synthetic disks in memory for tests.

use std::io;

use crate::{crc32, ReadAt};

/// The GUIDs of partition types, as their bytes on disk.
pub use crate::layout::{BASIC, EFI, MSR};

/// A disk in memory.
pub struct Memory(pub Vec<u8>);

impl Memory {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl ReadAt for Memory {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>> {
        usize::try_from(at)
            .ok()
            .and_then(|at| self.0.get(at..at.checked_add(len as usize)?))
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }
}

/// A GPT disk of `sectors` sectors of 512 bytes with the partitions `(type, first, last)`:
/// protective MBR, header at sector 1, 128 entries from sector 2. The backup table at the end is
/// not written.
pub fn gpt_disk(sectors: u64, partitions: &[([u8; 16], u64, u64)]) -> Vec<u8> {
    gpt_disk_of(512, sectors, partitions)
}

/// As [`gpt_disk`] with sectors of `sector` bytes.
pub fn gpt_disk_of(sector: u32, sectors: u64, partitions: &[([u8; 16], u64, u64)]) -> Vec<u8> {
    let ss = sector as usize;
    let list_sectors = (128 * 128usize).div_ceil(ss) as u64;
    let mut disk = vec![0u8; sectors as usize * ss];
    disk[450] = 0xEE;
    disk[454] = 1;
    disk[458..462].copy_from_slice(&(sectors as u32 - 1).to_le_bytes());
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
    header[..8].copy_from_slice(crate::layout::GPT_SIGNATURE);
    header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
    header[12..16].copy_from_slice(&92u32.to_le_bytes());
    header[24..32].copy_from_slice(&1u64.to_le_bytes());
    header[32..40].copy_from_slice(&(sectors - 1).to_le_bytes());
    header[40..48].copy_from_slice(&(2 + list_sectors).to_le_bytes());
    header[48..56].copy_from_slice(&(sectors - 2 - list_sectors).to_le_bytes());
    header[72..80].copy_from_slice(&2u64.to_le_bytes());
    header[80..84].copy_from_slice(&128u32.to_le_bytes());
    header[84..88].copy_from_slice(&128u32.to_le_bytes());
    header[88..92].copy_from_slice(&crc32(&list).to_le_bytes());
    let sum = crc32(&header);
    header[16..20].copy_from_slice(&sum.to_le_bytes());
    disk[ss..ss + 92].copy_from_slice(&header);
    disk[2 * ss..2 * ss + list.len()].copy_from_slice(&list);
    disk
}

/// Makes `sector` (of 512 bytes) begin an NTFS volume.
pub fn ntfs_boot(disk: &mut [u8], sector: u64) {
    let at = (sector * 512) as usize;
    disk[at + 3..at + 11].copy_from_slice(b"NTFS    ");
}
