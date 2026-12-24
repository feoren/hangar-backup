//! One volume of a disk, in the form the `ntfs` crate reads it.
//!
//! The crate finds the file table (MFT) with the first record of that table alone. The table of a
//! large or old volume is described by more records than that, and then every file beyond the
//! first pieces is unreachable. So the crate gets to see a table in one piece: behind the end of the
//! volume stand a made up first record, which says so, and the table as the pieces make it up.

use std::io::{self, Read, Seek, SeekFrom};

use super::blocks::Disk;

pub const BOOT_BYTES: usize = 512;
/// Where the boot sector names the cluster of the file table.
const TABLE_CLUSTER: usize = 48;

/// Consecutive bytes of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    /// Within the value.
    pub start: u64,
    pub len: u64,
    /// Within the volume; `None` for zeros that take no place.
    pub place: Option<u64>,
}

/// The extent that holds the byte `at` of a value.
pub fn extent_at(extents: &[Extent], at: u64) -> Option<Extent> {
    let next = extents.partition_point(|extent| extent.start <= at);
    let extent = *extents.get(next.checked_sub(1)?)?;
    (at - extent.start < extent.len).then_some(extent)
}

pub struct Volume {
    pub disk: Disk,
    offset: u64,
    pub len: u64,
    boot: [u8; BOOT_BYTES],
    /// Where the made up record stands, the table right behind it.
    record_at: u64,
    record: Vec<u8>,
    table_at: u64,
    pub table: Vec<Extent>,
    at: u64,
}

impl Volume {
    /// Reads the volume as it is until [`Volume::set_table`].
    pub fn new(disk: Disk, offset: u64, len: u64) -> Self {
        Self {
            disk,
            offset,
            len,
            boot: [0; BOOT_BYTES],
            record_at: u64::MAX,
            record: Vec::new(),
            table_at: u64::MAX,
            table: Vec::new(),
            at: 0,
        }
    }

    pub fn read_into(&mut self, at: u64, out: &mut [u8]) -> io::Result<()> {
        let end = at.checked_add(out.len() as u64);
        if end.is_none_or(|end| end > self.len) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.disk.read_into(self.offset + at, out)
    }

    /// From here on the crate sees a table of `records` records in one piece. `cluster` is at least
    /// 512 and at most 2 MiB, `record_bytes` 1024 to 4096.
    pub fn set_table(
        &mut self,
        boot: [u8; BOOT_BYTES],
        cluster: u32,
        record_bytes: u32,
        records: u64,
    ) {
        let cluster = u64::from(cluster);
        let record_len = u64::from(record_bytes);
        self.record_at = self.len.next_multiple_of(cluster) + cluster;
        self.table_at = self.record_at + record_len.next_multiple_of(cluster);
        let bytes = records * record_len;
        self.record = table_record(
            record_bytes as usize,
            self.table_at / cluster,
            bytes.div_ceil(cluster),
            cluster,
            bytes,
        );
        self.boot = boot;
        let number = (self.record_at / cluster).to_le_bytes();
        self.boot[TABLE_CLUSTER..TABLE_CLUSTER + 8].copy_from_slice(&number);
    }

    /// Bytes of a value that has them there, zeros where it takes no place.
    pub fn read_extents(
        &mut self,
        extents: &[Extent],
        mut at: u64,
        mut out: &mut [u8],
    ) -> io::Result<()> {
        while !out.is_empty() {
            let extent = extent_at(extents, at).ok_or(io::ErrorKind::UnexpectedEof)?;
            let within = at - extent.start;
            let len = (extent.len - within).min(out.len() as u64);
            let (now, rest) = out.split_at_mut(len as usize);
            match extent.place {
                Some(place) => self.read_into(place + within, now)?,
                None => now.fill(0),
            }
            at += len;
            out = rest;
        }
        Ok(())
    }
}

/// The record of a file of `bytes` bytes that lies in one piece.
fn table_record(record: usize, cluster: u64, clusters: u64, size: u64, bytes: u64) -> Vec<u8> {
    const MARKS: usize = 0x30;
    const DATA: usize = 0x48;
    const RUNS: usize = 0x40;
    const DATA_LEN: usize = 0x58;
    let mut out = vec![0; record];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    let sectors = (record / 512) as u16;
    put(0, b"FILE");
    put(4, &(MARKS as u16).to_le_bytes());
    put(6, &(sectors + 1).to_le_bytes());
    put(0x10, &1_u16.to_le_bytes());
    put(0x14, &(DATA as u16).to_le_bytes());
    put(0x16, &1_u16.to_le_bytes());
    put(0x18, &((DATA + DATA_LEN + 8) as u32).to_le_bytes());
    put(0x1C, &(record as u32).to_le_bytes());
    // Every sector of a record ends in this mark; what belongs there, zeros, follows it here.
    put(MARKS, &1_u16.to_le_bytes());
    for sector in 1..=usize::from(sectors) {
        put(sector * 512 - 2, &1_u16.to_le_bytes());
    }
    put(DATA, &0x80_u32.to_le_bytes());
    put(DATA + 4, &(DATA_LEN as u32).to_le_bytes());
    put(DATA + 8, &[1]);
    put(DATA + 10, &(RUNS as u16).to_le_bytes());
    put(DATA + 24, &clusters.saturating_sub(1).to_le_bytes());
    put(DATA + 32, &(RUNS as u16).to_le_bytes());
    put(DATA + 40, &(clusters * size).to_le_bytes());
    put(DATA + 48, &bytes.to_le_bytes());
    put(DATA + 56, &bytes.to_le_bytes());
    put(DATA + RUNS, &[0x88]);
    put(DATA + RUNS + 1, &clusters.to_le_bytes());
    put(DATA + RUNS + 9, &cluster.to_le_bytes());
    put(DATA + DATA_LEN, &u32::MAX.to_le_bytes());
    out
}

impl Read for Volume {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let at = self.at;
        let within = |start: u64, len: usize| {
            let from = usize::try_from(at.checked_sub(start)?).ok()?;
            (from < len).then_some(from)
        };
        let len = if let Some(from) = within(0, self.boot.len()) {
            let len = out.len().min(self.boot.len() - from);
            out[..len].copy_from_slice(&self.boot[from..from + len]);
            len
        } else if let Some(from) = within(self.record_at, self.record.len()) {
            let len = out.len().min(self.record.len() - from);
            out[..len].copy_from_slice(&self.record[from..from + len]);
            len
        } else if at >= self.table_at {
            let table = std::mem::take(&mut self.table);
            let read = self.read_extents(&table, at - self.table_at, out);
            self.table = table;
            read?;
            out.len()
        } else {
            self.read_into(at, out)?;
            out.len()
        };
        self.at += len as u64;
        Ok(len)
    }
}

impl Seek for Volume {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(_) => None,
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}
