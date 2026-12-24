//! A GUID partition table written to a larger disk: its second copy belongs at the end.

use crate::{crc32, le32, le64, Layout, LayoutError, ReadAt, Style};

/// UEFI reserves at least this much for the list of partitions.
const MIN_LIST_BYTES: u64 = 16 * 1024;

/// Bytes to write over the image on the target; whole sectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    pub offset: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum GrowError {
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error("the disk has no GUID partition table")]
    NotGpt,
    #[error("the target is smaller than the disk")]
    TooSmall,
}

impl From<std::io::Error> for GrowError {
    fn from(error: std::io::Error) -> Self {
        Self::Layout(LayoutError::Read(error))
    }
}

/// What differs between the image of a GPT disk and that disk on a target of `target_bytes`: the
/// protective master boot record, the first header, and the second list and header at the new end.
/// Sorted by offset; empty when the target has as many sectors as the disk. The old second copy
/// stays where it was, in what is now free space.
pub fn grow_gpt<R: ReadAt + ?Sized>(
    disk: &mut R,
    target_bytes: u64,
) -> Result<Vec<Patch>, GrowError> {
    let layout = Layout::read(disk)?.ok_or(GrowError::NotGpt)?;
    if layout.style != Style::Gpt {
        return Err(GrowError::NotGpt);
    }
    if target_bytes < disk.len() {
        return Err(GrowError::TooSmall);
    }
    let sector = layout.sector;
    let ss = u64::from(sector);
    let sectors = target_bytes / ss;
    if sectors == disk.len() / ss {
        return Ok(Vec::new());
    }
    // All of it was checked by `Layout::read`.
    let mut header = disk.read_at(ss, sector)?;
    let size = le32(&header, 12) as usize;
    let entries_at = le64(&header, 72);
    let list_bytes = u64::from(le32(&header, 80)) * u64::from(le32(&header, 84));
    let mut list = disk.read_at(entries_at * ss, list_bytes as u32)?;
    let reserved = list_bytes.max(MIN_LIST_BYTES).div_ceil(ss);
    let last = sectors - 1;
    let list_at = last.checked_sub(reserved).ok_or(GrowError::TooSmall)?;
    let last_usable = list_at.checked_sub(1).ok_or(GrowError::TooSmall)?;
    if layout
        .partitions
        .iter()
        .any(|partition| (partition.offset + partition.len) / ss > last_usable + 1)
    {
        return Err(GrowError::TooSmall);
    }

    let seal = |header: &mut [u8]| {
        header[16..20].fill(0);
        let sum = crc32(&header[..size]);
        header[16..20].copy_from_slice(&sum.to_le_bytes());
    };
    header[32..40].copy_from_slice(&last.to_le_bytes());
    header[48..56].copy_from_slice(&last_usable.to_le_bytes());
    seal(&mut header);
    let mut second = header.clone();
    second[24..32].copy_from_slice(&last.to_le_bytes());
    second[32..40].copy_from_slice(&1u64.to_le_bytes());
    second[72..80].copy_from_slice(&list_at.to_le_bytes());
    seal(&mut second);
    list.resize((reserved * ss) as usize, 0);

    let mut patches = Vec::new();
    let mut record = disk.read_at(0, sector)?;
    let covered = u32::try_from(last).unwrap_or(u32::MAX);
    let mut changed = false;
    if record[510..512] == [0x55, 0xAA] {
        for entry in record[446..510].chunks_mut(16) {
            if entry[4] == 0xEE {
                entry[12..16].copy_from_slice(&covered.to_le_bytes());
                changed = true;
            }
        }
    }
    if changed {
        patches.push(Patch {
            offset: 0,
            bytes: record,
        });
    }
    patches.extend([
        Patch {
            offset: ss,
            bytes: header,
        },
        Patch {
            offset: list_at * ss,
            bytes: list,
        },
        Patch {
            offset: last * ss,
            bytes: second,
        },
    ]);
    Ok(patches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{gpt_disk_of, Memory, BASIC, EFI};

    #[test]
    fn the_second_table_moves_to_the_end_of_a_larger_disk() {
        for (sector, sectors, larger) in [(512u32, 4096u64, 9000u64), (4096, 512, 513)] {
            let ss = sector as usize;
            let image = gpt_disk_of(sector, sectors, &[(EFI, 40, 100), (BASIC, 101, 400)]);
            let before = Layout::read(&mut Memory::new(image.clone())).unwrap();
            // A few bytes more than whole sectors, which are left alone.
            let target_bytes = larger * u64::from(sector) + 7;
            let patches = grow_gpt(&mut Memory::new(image.clone()), target_bytes).unwrap();
            let mut target = image.clone();
            target.resize(target_bytes as usize, 0);
            for patch in &patches {
                let at = patch.offset as usize;
                assert_eq!((at % ss, patch.bytes.len() % ss), (0, 0));
                target[at..at + patch.bytes.len()].copy_from_slice(&patch.bytes);
            }
            assert!(patches
                .windows(2)
                .all(|two| { two[0].offset + two[0].bytes.len() as u64 <= two[1].offset }));
            assert_eq!(
                Layout::read(&mut Memory::new(target.clone())).unwrap(),
                before
            );
            // The partitions themselves are untouched.
            assert_eq!(target[40 * ss..401 * ss], image[40 * ss..401 * ss]);
            assert_eq!(target[454..462][4..], (larger as u32 - 1).to_le_bytes());

            let last = larger - 1;
            let second = &target[last as usize * ss..][..92];
            let mut plain = second.to_vec();
            plain[16..20].fill(0);
            assert_eq!(le32(second, 16), crc32(&plain));
            assert_eq!((le64(second, 24), le64(second, 32)), (last, 1));
            assert_eq!(le64(&target[ss..], 32), last);
            let list_at = le64(second, 72);
            assert_eq!(list_at, last - 16 * 1024 / u64::from(sector));
            assert_eq!(le64(second, 48), list_at - 1);
            let list = &target[list_at as usize * ss..][..128 * 128];
            assert_eq!(le32(second, 88), crc32(list));
            assert_eq!(list, &image[2 * ss..][..128 * 128]);
        }
    }

    #[test]
    fn a_target_of_the_same_size_needs_nothing_and_a_smaller_one_is_refused() {
        let image = gpt_disk_of(512, 4096, &[(BASIC, 40, 4000)]);
        let grow = |bytes| grow_gpt(&mut Memory::new(image.clone()), bytes);
        assert_eq!(grow(4096 * 512).unwrap(), []);
        assert!(matches!(grow(4095 * 512), Err(GrowError::TooSmall)));
        let none = grow_gpt(&mut Memory::new(vec![0; 4096 * 512]), 8192 * 512);
        assert!(matches!(none, Err(GrowError::NotGpt)));
    }
}
