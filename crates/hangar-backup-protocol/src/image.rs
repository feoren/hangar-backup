//! Block images: a source read as one run of bytes, cut into fixed blocks of 1 MiB at their place in
//! it. The list of blocks is kept like a file list, in pages (ADR 0005).
//!
//! A block is either a chunk of the store or zeros, which have no chunk. The last block of a part is
//! as short as the part is, so nothing is padded and a restore writes exactly the bytes that were
//! read.

use serde::{Deserialize, Serialize};

use crate::{ChunkId, ChunkRef, MAX_PATH_BYTES};

/// The size of every block but the last of a part.
pub const IMAGE_BLOCK_BYTES: u32 = 1024 * 1024;
/// Blocks on one page: 16 GiB of the image, about a megabyte of JSON.
pub const MAX_IMAGE_PAGE_BLOCKS: usize = 16 * 1024;
/// Parts of one image; later the partitions of a disk.
pub const MAX_IMAGE_PARTS: usize = 128;
/// 64 TiB in all. Beyond it a browser could not count them exactly, and no disk is that large.
pub const MAX_IMAGE_BLOCKS: u64 = 1 << 26;

/// One block of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<ChunkId>", into = "Option<ChunkId>")]
pub enum Block {
    /// Only zero bytes; kept as such, without a chunk.
    Zero,
    /// A chunk of the plain bytes of the block, named by their SHA-256.
    Chunk(ChunkId),
}

impl From<Option<ChunkId>> for Block {
    fn from(id: Option<ChunkId>) -> Self {
        id.map_or(Self::Zero, Self::Chunk)
    }
}

impl From<Block> for Option<ChunkId> {
    fn from(block: Block) -> Self {
        match block {
            Block::Zero => None,
            Block::Chunk(id) => Some(id),
        }
    }
}

impl Block {
    /// The block of these bytes: zeros when there is nothing else in them.
    pub fn of(bytes: &[u8]) -> Self {
        if bytes.iter().all(|byte| *byte == 0) {
            Self::Zero
        } else {
            Self::Chunk(ChunkId::of(bytes))
        }
    }
}

/// A run of bytes of the image that has its own length: one disk, later one partition of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImagePart {
    /// In bytes, at least 1.
    pub len: u64,
    /// The logical sector size of the disk, 512 or 4096, as it was measured; only for an image of
    /// a whole disk, which is written only onto a disk of the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sector: Option<u32>,
}

impl ImagePart {
    pub fn blocks(self) -> u64 {
        self.len.div_ceil(u64::from(IMAGE_BLOCK_BYTES))
    }
}

/// One page of the block list. Every page names the parts and where it begins, so that it can be
/// read and checked alone: by the sweep, by a rebuilt database, by a restore at any page.
///
/// The blocks of all parts follow one another in the order of the parts; `first` counts them from
/// the start of the image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImagePage {
    /// Counts up from 0, like the pages of a file list.
    pub page: u32,
    pub parts: Vec<ImagePart>,
    /// The number of the first block of this page in the whole image.
    pub first: u64,
    /// 1 to [`MAX_IMAGE_PAGE_BLOCKS`].
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    #[error("an image has 1 to 128 parts of at least one byte, and at most 64 TiB in all")]
    Parts,
    #[error("a page has 1 to 16384 blocks, which lie inside the image")]
    Blocks,
}

/// The blocks of all parts, or `None` when they are more than an image may have.
pub fn total_blocks(parts: &[ImagePart]) -> Option<u64> {
    let mut total = 0u64;
    for part in parts {
        total = total.checked_add(part.blocks())?;
    }
    (total <= MAX_IMAGE_BLOCKS).then_some(total)
}

/// The size of the image in bytes.
pub fn total_bytes(parts: &[ImagePart]) -> Option<u64> {
    parts
        .iter()
        .try_fold(0u64, |total, part| total.checked_add(part.len))
}

/// Checks the parts alone.
pub fn validate_parts(parts: &[ImagePart]) -> Result<u64, ImageError> {
    let whole_sectors = |part: &ImagePart| match part.sector {
        None => true,
        Some(sector) => matches!(sector, 512 | 4096) && part.len.is_multiple_of(sector.into()),
    };
    if parts.is_empty()
        || parts.len() > MAX_IMAGE_PARTS
        || parts
            .iter()
            .any(|part| part.len == 0 || !whole_sectors(part))
    {
        return Err(ImageError::Parts);
    }
    total_blocks(parts).ok_or(ImageError::Parts)
}

impl ImagePage {
    /// What can be told of the page alone.
    pub fn validate(&self) -> Result<(), ImageError> {
        let total = validate_parts(&self.parts)?;
        let fits = !self.blocks.is_empty()
            && self.blocks.len() <= MAX_IMAGE_PAGE_BLOCKS
            && self
                .first
                .checked_add(self.blocks.len() as u64)
                .is_some_and(|end| end <= total);
        fits.then_some(()).ok_or(ImageError::Blocks)
    }

    /// The lengths of this page's blocks in bytes, in order. Only for a page that passed
    /// [`ImagePage::validate`].
    pub fn lengths(&self) -> impl Iterator<Item = u32> + '_ {
        let block_bytes = u64::from(IMAGE_BLOCK_BYTES);
        let mut start = 0u64;
        let mut parts = self.parts.iter();
        let mut current = parts.next();
        (self.first..).take(self.blocks.len()).map(move |block| {
            while let Some(part) = current {
                if block < start + part.blocks() {
                    // The last block of a part holds what is left.
                    let left = part.len - (block - start) * block_bytes;
                    return u32::try_from(left.min(block_bytes)).unwrap_or(IMAGE_BLOCK_BYTES);
                }
                start += part.blocks();
                current = parts.next();
            }
            0
        })
    }

    /// The chunks this page names, each with the length of its block.
    pub fn chunk_refs(&self) -> Vec<ChunkRef> {
        let mut refs = Vec::new();
        for (block, len) in self.blocks.iter().zip(self.lengths()) {
            if let Block::Chunk(id) = block {
                refs.push(ChunkRef { id: *id, len });
            }
        }
        refs
    }
}

/// Whether a path names a source or a target of an image: a file or a device, in the form of the
/// device it is on (`\\.\PhysicalDrive1`, `/dev/sdb`, `C:\images\disk.img`). It is never taken apart
/// by the server and never joined to another path, so only what cannot be a name is refused, and a
/// relative one: it would lead wherever the agent happens to run, on Windows the system folder.
pub fn validate_image_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let absolute = path.starts_with('/')
        || path.starts_with(r"\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'));
    absolute && path.len() <= MAX_PATH_BYTES && !path.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(parts: &[u64], first: u64, blocks: Vec<Block>) -> ImagePage {
        ImagePage {
            page: 0,
            parts: parts
                .iter()
                .map(|len| ImagePart {
                    len: *len,
                    sector: None,
                })
                .collect(),
            first,
            blocks,
        }
    }

    const MIB: u64 = IMAGE_BLOCK_BYTES as u64;

    #[test]
    fn a_block_is_a_chunk_id_or_null_on_the_wire() {
        let id = ChunkId::of(b"abc");
        let blocks = vec![Block::Zero, Block::Chunk(id)];
        let json = serde_json::to_value(&blocks).unwrap();
        assert_eq!(json, serde_json::json!([null, id.to_string()]));
        assert_eq!(serde_json::from_value::<Vec<Block>>(json).unwrap(), blocks);
        assert!(serde_json::from_str::<Block>("\"nope\"").is_err());
    }

    #[test]
    fn zeros_have_no_chunk() {
        assert_eq!(Block::of(&[0; 4096]), Block::Zero);
        assert_eq!(Block::of(b"x"), Block::Chunk(ChunkId::of(b"x")));
        let mut almost = vec![0u8; 1000];
        almost[999] = 1;
        assert!(matches!(Block::of(&almost), Block::Chunk(_)));
    }

    #[test]
    fn the_last_block_of_each_part_is_as_short_as_the_part() {
        let one = page(&[2 * MIB + 5, MIB], 0, vec![Block::Zero; 4]);
        let lengths: Vec<u64> = one.lengths().map(u64::from).collect();
        assert_eq!(lengths, [MIB, MIB, 5, MIB]);
        // Beginning in the middle of a part.
        let later = page(&[2 * MIB + 5, MIB], 2, vec![Block::Zero; 2]);
        let lengths: Vec<u64> = later.lengths().map(u64::from).collect();
        assert_eq!(lengths, [5, MIB]);
        assert_eq!(total_blocks(&one.parts), Some(4));
        assert_eq!(total_bytes(&one.parts), Some(3 * MIB + 5));
    }

    #[test]
    fn chunk_refs_skip_the_zeros_and_carry_the_length() {
        let id = ChunkId::of(b"a");
        let one = page(&[MIB + 3], 0, vec![Block::Chunk(id), Block::Chunk(id)]);
        let refs = one.chunk_refs();
        assert_eq!(refs[0].len, IMAGE_BLOCK_BYTES);
        assert_eq!(refs[1].len, 3);
        let zeros = page(&[MIB], 0, vec![Block::Zero]);
        assert!(zeros.chunk_refs().is_empty());
    }

    #[test]
    fn a_sector_size_is_512_or_4096_and_left_out_when_unknown() {
        let part = |len, sector| validate_parts(&[ImagePart { len, sector }]);
        assert!(part(MIB, Some(512)).is_ok());
        assert!(part(MIB, Some(4096)).is_ok());
        assert!(part(MIB, Some(1024)).is_err());
        assert!(part(MIB + 512, Some(4096)).is_err());
        let unknown = ImagePart {
            len: 1,
            sector: None,
        };
        let json = serde_json::to_value(unknown).unwrap();
        assert_eq!(json, serde_json::json!({ "len": 1 }));
        assert_eq!(serde_json::from_value::<ImagePart>(json).unwrap(), unknown);
    }

    #[test]
    fn a_page_has_to_lie_inside_the_image() {
        let ok =
            |parts: &[u64], first, count| page(parts, first, vec![Block::Zero; count]).validate();
        assert_eq!(ok(&[3 * MIB], 0, 3), Ok(()));
        assert_eq!(ok(&[3 * MIB], 2, 1), Ok(()));
        assert_eq!(ok(&[3 * MIB], 2, 2), Err(ImageError::Blocks));
        assert_eq!(ok(&[3 * MIB], 0, 0), Err(ImageError::Blocks));
        assert_eq!(ok(&[3 * MIB], u64::MAX, 1), Err(ImageError::Blocks));
        assert_eq!(ok(&[], 0, 1), Err(ImageError::Parts));
        assert_eq!(ok(&[0], 0, 1), Err(ImageError::Parts));
        assert_eq!(ok(&[MIB; 129], 0, 1), Err(ImageError::Parts));
        assert_eq!(ok(&[u64::MAX], 0, 1), Err(ImageError::Parts));
        assert_eq!(ok(&[u64::MAX, u64::MAX], 0, 1), Err(ImageError::Parts));
        let many = vec![Block::Zero; MAX_IMAGE_PAGE_BLOCKS + 1];
        assert_eq!(
            page(&[1 << 40], 0, many).validate(),
            Err(ImageError::Blocks)
        );
    }

    #[test]
    fn unknown_fields_are_refused() {
        let json = serde_json::json!({
            "page": 0, "parts": [{ "len": 1 }], "first": 0, "blocks": [null], "extra": 1
        });
        assert!(serde_json::from_value::<ImagePage>(json).is_err());
    }

    #[test]
    fn a_path_of_an_image_may_be_a_device() {
        for path in [
            "\\\\.\\PhysicalDrive1",
            "/dev/sdb",
            "C:\\images\\a.img",
            "C:/images/a.img",
            "\\\\?\\E:\\images\\a.img",
        ] {
            assert!(validate_image_path(path), "{path}");
        }
        // Relative names would lead wherever the agent runs.
        for path in [
            "",
            "  ",
            "/dev/\0sdb",
            "a\nb",
            "disk.img",
            "images/a.img",
            "C:a.img",
            "C:",
        ] {
            assert!(!validate_image_path(path), "{path:?}");
        }
        assert!(!validate_image_path(&"a".repeat(MAX_PATH_BYTES + 1)));
    }
}
