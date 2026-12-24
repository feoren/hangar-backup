//! The parts of a whole disk image that need no operating system call (ADR 0005, slice 2a): the
//! plan of which part of the disk is read from where, and the free clusters of a volume left out.
//!
//! The image of a disk stays what it is in slice 1: every byte of the disk, in order, in blocks of
//! 1 MiB. Nothing here changes that. What this adds is where the bytes of a block may come from:
//! the partition table, the EFI system partition, the reserved partition and the space between
//! partitions are read from the disk as it is; an NTFS volume is read from a second source (a
//! shadow copy, which is consistent while the live volume is not), and a block that holds only
//! free clusters of that volume is stored as zeros without reading it. Restoring the image writes
//! the whole disk again, so the table comes back with it.
//!
//! The partition table itself is read by `hangar_backup_disk`, which the server uses too.

#[cfg(test)]
use std::io;

use hangar_backup_disk::{Kind, Layout};
#[cfg(test)]
use hangar_backup_disk::{LayoutError, ReadAt};

use crate::image::{Blocks, SourceError};

/// A source of blocks as the reader of the partition table wants it.
#[cfg(test)]
struct Table<'a>(&'a mut dyn Blocks);

#[cfg(test)]
impl ReadAt for Table<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>> {
        self.0.read_at(at, len).map_err(io::Error::other)
    }
}

/// The partition table of a source, or `None` for one that has none, see [`Layout::read`].
#[cfg(test)]
pub fn read_layout(disk: &mut dyn Blocks) -> Result<Option<Layout>, LayoutError> {
    Layout::read(&mut Table(disk))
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

/// The map of a volume as it comes in, kept as one bit per MiB: the image is taken in blocks of
/// that size, and the map of every cluster of a large volume takes hundreds of MiB.
#[cfg(any(windows, test))]
struct Condensed {
    cluster_bytes: u64,
    /// How many clusters one bit stands for; 1 when a cluster is a MiB or more.
    per: u64,
    used: Vec<u8>,
    /// Clusters added so far.
    told: u64,
}

#[cfg(any(windows, test))]
impl Condensed {
    fn new(cluster_bytes: u64) -> Self {
        Self {
            cluster_bytes,
            per: ((1 << 20) / cluster_bytes.max(1)).max(1),
            used: Vec::new(),
            told: 0,
        }
    }

    /// The next stretch of the map, one bit per cluster.
    fn add(&mut self, map: &[u8]) {
        for byte in map {
            for bit in 0..8 {
                let group = (self.told + bit) / self.per;
                let at = (group / 8) as usize;
                if at >= self.used.len() {
                    self.used.push(0);
                }
                self.used[at] |= (byte >> bit & 1) << (group % 8);
            }
            self.told += 8;
        }
    }

    /// Of a volume of `count` clusters. A last stretch that is not whole is not known as free.
    fn finish(self, count: u64) -> Clusters {
        Clusters {
            cluster_bytes: self.cluster_bytes * self.per,
            count: count / self.per,
            used: self.used,
        }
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
    let mut condensed = Condensed::new(cluster_bytes);
    let mut told = 0u64;
    // The answer may be cut short; it begins at the cluster asked for, rounded down to eight.
    const HEADER: usize = 16;
    let mut answer = vec![0u8; HEADER + (1 << 20)];
    while told < count {
        let start = STARTING_LCN_INPUT_BUFFER {
            StartingLcn: told as i64,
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
        condensed.add(&answer[HEADER..HEADER + got]);
        told += got as u64 * 8;
    }
    Ok(condensed.finish(count))
}

#[cfg(test)]
mod tests {
    use hangar_backup_disk::testing::{gpt_disk, ntfs_boot, BASIC, EFI};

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

    #[test]
    fn the_map_of_a_volume_is_kept_as_one_bit_per_mib() {
        // Clusters of 4 KiB, 256 to a MiB; 3 MiB and a rest of a volume.
        let count = 3 * 256 + 8;
        let mut map = vec![0u8; count / 8];
        map[32 + 5] = 0b100;
        let mut condensed = Condensed::new(4096);
        // In pieces that do not end where a MiB does.
        for piece in map.chunks(7) {
            condensed.add(piece);
        }
        let clusters = condensed.finish(count as u64);
        assert_eq!(clusters.used.len(), 1);
        let mib = 1 << 20;
        assert!(clusters.is_free(0, mib));
        assert!(!clusters.is_free(u64::from(mib), mib));
        assert!(clusters.is_free(2 * u64::from(mib), mib));
        assert!(!clusters.is_free(3 * u64::from(mib), 4096));
    }

    #[test]
    fn the_plan_covers_the_whole_disk_and_reads_only_ntfs_from_a_volume() {
        let mut bytes = gpt_disk(4096, &[(EFI, 34, 233), (BASIC, 434, 3000)]);
        ntfs_boot(&mut bytes, 434);
        let mut disk = Memory::new(bytes);
        let layout = read_layout(&mut disk).unwrap().unwrap();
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
        let layout = read_layout(&mut disk).unwrap().unwrap();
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
        let layout = read_layout(&mut disk).unwrap().unwrap();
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
