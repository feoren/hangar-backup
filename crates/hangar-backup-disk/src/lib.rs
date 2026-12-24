//! The partition table of a disk, read from the bytes of the disk itself (ADR 0005), and moving the
//! second copy of a GUID partition table to the end of a larger disk.
//!
//! The table is read from the bytes and not asked of the system
//! (`IOCTL_DISK_GET_DRIVE_LAYOUT_EX`): it is the same on every system, it can be tested on a file or
//! on an image, and it is checked here the way a restore would depend on it: the checksums, the
//! bounds, no overlap. Every byte is untrusted: it may come from a damaged disk or from an image an
//! agent sent.

mod grow;
mod layout;
#[cfg(feature = "testing")]
pub mod testing;

use std::io::{self, Read, Seek, SeekFrom};

pub use grow::{grow_gpt, GrowError, Patch};
pub use layout::{Kind, Layout, LayoutError, Partition, Style};

/// Where the bytes of a disk come from: a size and the bytes at a place.
pub trait ReadAt {
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `len` bytes at `at`, all of them or an error.
    fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>>;
}

/// A file, or anything else that can seek. A Windows device cannot tell its size by seeking and
/// reads whole sectors only; it needs a [`ReadAt`] of its own.
pub struct Seekable<R> {
    inner: R,
    len: u64,
}

impl<R: Read + Seek> Seekable<R> {
    pub fn new(mut inner: R) -> io::Result<Self> {
        let len = inner.seek(SeekFrom::End(0))?;
        Ok(Self { inner, len })
    }
}

impl<R: Read + Seek> ReadAt for Seekable<R> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>> {
        self.inner.seek(SeekFrom::Start(at))?;
        let mut bytes = vec![0; len as usize];
        self.inner.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// CRC-32 as the partition table uses it (IEEE, reflected).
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
