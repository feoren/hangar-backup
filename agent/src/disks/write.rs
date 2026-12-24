//! Writes the image of a disk onto a disk and checks it. Knows nothing about where the pages and
//! chunks come from or how the target was opened: the order of the server and the boot stick both
//! use it.
//!
//! The order of the writes is chosen so that a restore that breaks off leaves nothing that looks
//! like a disk that could be started: first the partition tables of the target are zeroed, then
//! everything behind the table is written and checked, and the table comes last, its first sectors
//! after all the rest.

use std::io;

use bytes::Bytes;
use hangar_backup_disk::{grow_gpt, GrowError, Layout, LayoutError, Patch, ReadAt, Style};
use hangar_backup_protocol::image::{
    total_blocks, total_bytes, Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES,
};
use hangar_backup_protocol::ChunkId;

use crate::api::ApiError;
use crate::fetch::FetchError;

const BLOCK: u64 = IMAGE_BLOCK_BYTES as u64;
/// How far from the start and the end of the image the partition tables are looked for.
const TABLE_REACH: u64 = 8 * BLOCK;

/// Where the block list and the chunks of an image come from.
pub trait Pages {
    /// Page `number` of the block list, as it was sent. It is checked here.
    fn page(&mut self, number: u32) -> Result<ImagePage, FetchError>;

    /// Chunk `index` of `page.chunk_refs()`. Mostly asked forwards, one after the other. What it
    /// gives is checked here against the list.
    fn chunk(&mut self, page: &ImagePage, index: usize) -> Result<Bytes, FetchError>;
}

/// The disk that is written. Every place and length given to it is a multiple of its sector size.
pub trait Target {
    /// The size in bytes.
    fn len(&self) -> u64;

    fn sector(&self) -> u32;

    fn write_at(&mut self, at: u64, bytes: &[u8]) -> io::Result<()>;

    /// Reads what the disk holds, not what a cache of the system remembers.
    fn read_at(&mut self, at: u64, bytes: &mut [u8]) -> io::Result<()>;

    fn flush(&mut self) -> io::Result<()>;

    /// The partition table was wiped or written: the system should look at it again.
    fn table_changed(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Writing,
    Checking,
}

/// How far a restore is, told before every block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub phase: Phase,
    /// While writing: every block behind the partition table that lies before this one has been
    /// written, so another try can be told to begin here.
    pub block: u64,
    pub blocks: u64,
    /// Bytes of the image written so far.
    pub bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("{0}")]
    Fetch(#[from] FetchError),
    #[error("the block list of the backup is not in order")]
    List,
    #[error("the image is not the image of a disk")]
    NotADisk,
    #[error("the disk holds {have} bytes and the image needs {need}")]
    TooSmall { have: u64, need: u64 },
    #[error("the disk has sectors of {target} bytes and the image is of another kind of disk")]
    Sector { target: u32 },
    #[error("the partition table cannot be moved to the end of the disk: {0}")]
    Grow(GrowError),
    #[error("the disk cannot be written at byte {at}: {error}")]
    Write { at: u64, error: io::Error },
    #[error("the disk cannot be read back at byte {at}: {error}")]
    ReadBack { at: u64, error: io::Error },
    #[error("the disk does not hold what the backup does: block {block} differs")]
    Differs { block: u64 },
    #[error("{0}")]
    Stopped(ApiError),
    #[error("{0}; the start of the disk could not be zeroed, so it may look like one to start")]
    Unwiped(Box<WriteError>),
}

/// What is written where, found out before the target is touched.
#[derive(Debug)]
pub struct Plan {
    parts: Vec<ImagePart>,
    /// The size of the image.
    pub bytes: u64,
    pub blocks: u64,
    target_bytes: u64,
    sector: u32,
    /// Sorted, whole sectors; what a larger disk needs in place of the image's bytes.
    patches: Vec<Patch>,
    /// Blocks before this one hold the first partition table and are written last.
    head: u64,
    /// Blocks from this one on hold the second table.
    tail: u64,
}

/// The block list, read by the number of a block.
struct List<'a> {
    pages: &'a mut dyn Pages,
    parts: Vec<ImagePart>,
    /// The first block of every page seen, and where the next one begins.
    firsts: Vec<u64>,
    /// The page at hand with the chunk number of each of its blocks.
    current: Option<(ImagePage, Vec<usize>)>,
    /// Why a read through [`ReadAt`] failed, which can only hand on an I/O error.
    failed: Option<FetchError>,
}

impl<'a> List<'a> {
    fn open(pages: &'a mut dyn Pages) -> Result<Self, WriteError> {
        let first = pages.page(0)?;
        first.validate().map_err(|_| WriteError::List)?;
        let mut list = Self {
            pages,
            parts: first.parts.clone(),
            firsts: vec![0],
            current: None,
            failed: None,
        };
        list.take(0, first)?;
        Ok(list)
    }

    fn take(&mut self, number: usize, page: ImagePage) -> Result<(), WriteError> {
        let fits = page.validate().is_ok()
            && page.page as usize == number
            && page.parts == self.parts
            && page.first == self.firsts[number];
        if !fits {
            return Err(WriteError::List);
        }
        if number + 1 == self.firsts.len() {
            self.firsts.push(page.first + page.blocks.len() as u64);
        }
        let mut chunks = 0;
        let numbers = page
            .blocks
            .iter()
            .map(|block| {
                let number = chunks;
                chunks += usize::from(matches!(block, Block::Chunk(_)));
                number
            })
            .collect();
        self.current = Some((page, numbers));
        Ok(())
    }

    fn fetch(&mut self, number: usize) -> Result<(), WriteError> {
        let asked = u32::try_from(number).map_err(|_| WriteError::List)?;
        let page = self.pages.page(asked)?;
        self.take(number, page)
    }

    /// Puts the page with block `index` at hand.
    fn turn_to(&mut self, index: u64) -> Result<(), WriteError> {
        let holds =
            |page: &ImagePage| page.first <= index && index - page.first < page.blocks.len() as u64;
        if self.current.as_ref().is_some_and(|(page, _)| holds(page)) {
            return Ok(());
        }
        // Pages have no fixed size: the ones not seen yet are walked through in order.
        while self.firsts.last().is_some_and(|next| *next <= index) {
            self.fetch(self.firsts.len() - 1)?;
        }
        let number = self.firsts.partition_point(|first| *first <= index) - 1;
        if !self.current.as_ref().is_some_and(|(page, _)| holds(page)) {
            self.fetch(number)?;
        }
        Ok(())
    }

    fn block(&mut self, index: u64) -> Result<Block, WriteError> {
        self.turn_to(index)?;
        let (page, _) = self.current.as_ref().ok_or(WriteError::List)?;
        let at = usize::try_from(index - page.first).map_err(|_| WriteError::List)?;
        page.blocks.get(at).copied().ok_or(WriteError::List)
    }

    /// The length of block `index` of an image of one part.
    fn len_of(&self, index: u64) -> usize {
        let left = self.parts[0].len.saturating_sub(index * BLOCK);
        usize::try_from(left.min(BLOCK)).unwrap_or(IMAGE_BLOCK_BYTES as usize)
    }

    /// The bytes of block `index`, checked against the list.
    fn data(&mut self, index: u64) -> Result<Vec<u8>, WriteError> {
        let block = self.block(index)?;
        let len = self.len_of(index);
        let Block::Chunk(id) = block else {
            return Ok(vec![0; len]);
        };
        let (page, numbers) = self.current.as_ref().ok_or(WriteError::List)?;
        let at = usize::try_from(index - page.first).map_err(|_| WriteError::List)?;
        let number = *numbers.get(at).ok_or(WriteError::List)?;
        let bytes = self.pages.chunk(page, number)?;
        if bytes.len() != len || ChunkId::of(&bytes) != id {
            return Err(FetchError::Damaged.into());
        }
        Ok(bytes.to_vec())
    }
}

/// The image as a disk, for the reader of the partition table.
impl ReadAt for List<'_> {
    fn len(&self) -> u64 {
        self.parts[0].len
    }

    fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>> {
        let end = at
            .checked_add(u64::from(len))
            .filter(|end| *end <= self.parts[0].len)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let mut bytes = Vec::with_capacity(len as usize);
        let mut position = at;
        while position < end {
            let index = position / BLOCK;
            let data = match self.data(index) {
                Ok(data) => data,
                Err(WriteError::Fetch(error)) => {
                    self.failed = Some(error);
                    return Err(io::ErrorKind::Other.into());
                }
                Err(error) => return Err(io::Error::other(error.to_string())),
            };
            let from = (position - index * BLOCK) as usize;
            let to = data.len().min((end - index * BLOCK) as usize);
            bytes.extend_from_slice(&data[from..to]);
            position += (to - from) as u64;
        }
        Ok(bytes)
    }
}

/// Looks at the image and says whether and how it goes onto a disk of this size and these
/// sectors. Reads only; nothing has been written when it fails.
pub fn prepare(pages: &mut dyn Pages, target_bytes: u64, sector: u32) -> Result<Plan, WriteError> {
    let mut list = List::open(pages)?;
    if list.parts.len() != 1 {
        return Err(WriteError::NotADisk);
    }
    let bytes = total_bytes(&list.parts).ok_or(WriteError::List)?;
    let blocks = total_blocks(&list.parts).ok_or(WriteError::List)?;
    if target_bytes < bytes {
        return Err(WriteError::TooSmall {
            have: target_bytes,
            need: bytes,
        });
    }
    // The sector size of the disk that was backed up, never guessed: an image without it could
    // only be written by luck.
    let measured = list.parts[0].sector == Some(sector);
    if !measured || bytes % u64::from(sector) != 0 {
        return Err(WriteError::Sector { target: sector });
    }
    let layout = match Layout::read_with_sector(&mut list, Some(sector)) {
        Ok(layout) => layout,
        Err(error @ LayoutError::Read(_)) => {
            return Err(match list.failed.take() {
                Some(fetch) => WriteError::Fetch(fetch),
                None => WriteError::Grow(error.into()),
            })
        }
        // A table that is damaged in the source is written as it is, and never moved.
        Err(_) => None,
    };
    let mut patches = Vec::new();
    let (mut first_partition, mut last_end) = (bytes, 0);
    if let Some(layout) = &layout {
        if layout.sector != sector {
            return Err(WriteError::Sector { target: sector });
        }
        for partition in &layout.partitions {
            first_partition = first_partition.min(partition.offset);
            last_end = last_end.max(partition.offset + partition.len);
        }
        if layout.style == Style::Gpt && target_bytes > bytes {
            patches =
                grow_gpt(&mut list, target_bytes).map_err(|error| match list.failed.take() {
                    Some(fetch) => WriteError::Fetch(fetch),
                    None => WriteError::Grow(error),
                })?;
        }
    }
    let head = first_partition
        .min(TABLE_REACH)
        .div_ceil(BLOCK)
        .clamp(1, blocks);
    let tail = (last_end.max(bytes.saturating_sub(TABLE_REACH)) / BLOCK)
        .min(blocks.saturating_sub(2))
        .max(head);
    Ok(Plan {
        parts: list.parts.clone(),
        bytes,
        blocks,
        target_bytes,
        sector,
        patches,
        head,
        tail,
    })
}

/// Puts what the patches say over the bytes at `at`; `false` when none of them does.
fn patch(patches: &[Patch], at: u64, bytes: &mut [u8]) -> bool {
    let end = at + bytes.len() as u64;
    let mut changed = false;
    for patch in patches {
        let patch_end = patch.offset + patch.bytes.len() as u64;
        let (from, to) = (patch.offset.max(at), patch_end.min(end));
        if from < to {
            bytes[(from - at) as usize..(to - at) as usize].copy_from_slice(
                &patch.bytes[(from - patch.offset) as usize..(to - patch.offset) as usize],
            );
            changed = true;
        }
    }
    changed
}

struct Writer<'a, 'w> {
    list: List<'a>,
    target: &'a mut dyn Target,
    plan: &'a Plan,
    watch: &'w mut dyn FnMut(Step) -> Result<(), ApiError>,
    written: u64,
    /// The writing of the first tables has begun.
    tables: bool,
}

impl Writer<'_, '_> {
    fn step(&mut self, phase: Phase, block: u64) -> Result<(), WriteError> {
        (self.watch)(Step {
            phase,
            block,
            blocks: self.plan.blocks,
            bytes: self.written,
        })
        .map_err(WriteError::Stopped)
    }

    fn put(&mut self, at: u64, bytes: &[u8]) -> Result<(), WriteError> {
        self.target
            .write_at(at, bytes)
            .map_err(|error| WriteError::Write { at, error })
    }

    fn get(&mut self, at: u64, bytes: &mut [u8]) -> Result<(), WriteError> {
        self.target
            .read_at(at, bytes)
            .map_err(|error| WriteError::ReadBack { at, error })
    }

    fn flush(&mut self) -> Result<(), WriteError> {
        self.target.flush().map_err(|error| WriteError::Write {
            at: self.written,
            error,
        })
    }

    /// Zeroes the first and the last MiB of the target, where the tables that are there now lie.
    fn wipe(&mut self) -> Result<(), WriteError> {
        let sector = u64::from(self.plan.sector);
        let end = self.plan.target_bytes / sector * sector;
        let zeros = vec![0u8; IMAGE_BLOCK_BYTES as usize];
        let len = BLOCK.min(end);
        self.put(0, &zeros[..len as usize])?;
        self.put(end - len, &zeros[..len as usize])?;
        self.flush()?;
        // Only so that the system drops what it knew; a restore does not depend on it.
        let _ = self.target.table_changed();
        Ok(())
    }

    /// What block `index` has to be on the target, and whether a patch changed it.
    fn expected(&mut self, index: u64) -> Result<Vec<u8>, WriteError> {
        let mut data = self.list.data(index)?;
        patch(&self.plan.patches, index * BLOCK, &mut data);
        Ok(data)
    }

    fn holds(&mut self, index: u64) -> Result<bool, WriteError> {
        let at = index * BLOCK;
        let len = self.list.len_of(index);
        let patched = patch(&self.plan.patches, at, &mut vec![0; len]);
        let mut found = vec![0; len];
        self.get(at, &mut found)?;
        Ok(if patched {
            found == self.expected(index)?
        } else {
            Block::of(&found) == self.list.block(index)?
        })
    }

    fn check(&mut self, index: u64) -> Result<(), WriteError> {
        self.step(Phase::Checking, index)?;
        match self.holds(index)? {
            true => Ok(()),
            false => Err(WriteError::Differs { block: index }),
        }
    }

    /// What the patches put behind the end of the image.
    fn beyond(&self) -> Vec<Patch> {
        let bytes = self.plan.bytes;
        // One that begins inside the image is cut there: what lies before is in the blocks.
        let behind = self.plan.patches.iter().filter_map(|patch| {
            let skip = usize::try_from(bytes.saturating_sub(patch.offset)).ok()?;
            let rest = patch.bytes.get(skip..).filter(|rest| !rest.is_empty())?;
            Some(Patch {
                offset: patch.offset.max(bytes),
                bytes: rest.to_vec(),
            })
        });
        behind.collect()
    }

    fn run(&mut self, resume_from: u64) -> Result<(), WriteError> {
        let (head, tail, blocks) = (self.plan.head, self.plan.tail, self.plan.blocks);
        self.step(Phase::Writing, head)?;
        self.wipe()?;
        for index in head..blocks {
            self.step(Phase::Writing, index)?;
            // Written by an earlier try: kept when it really is there.
            let there = index < resume_from.min(tail) && self.holds(index)?;
            if !there {
                let data = self.expected(index)?;
                self.put(index * BLOCK, &data)?;
            }
            self.written += self.list.len_of(index) as u64;
        }
        let beyond = self.beyond();
        for patch in &beyond {
            self.put(patch.offset, &patch.bytes)?;
        }
        self.flush()?;
        for index in head..blocks {
            self.check(index)?;
        }
        for patch in &beyond {
            let mut found = vec![0; patch.bytes.len()];
            self.get(patch.offset, &mut found)?;
            if found != patch.bytes {
                return Err(WriteError::Differs {
                    block: patch.offset / BLOCK,
                });
            }
        }
        // Everything else is there and right: now the tables, the start of the disk last.
        self.tables = true;
        for index in (1..head).rev() {
            self.step(Phase::Writing, index)?;
            let data = self.expected(index)?;
            self.put(index * BLOCK, &data)?;
            self.written += data.len() as u64;
        }
        self.step(Phase::Writing, 0)?;
        let first = self.expected(0)?;
        // The master boot record and the header of a partition table.
        let start = (2 * self.plan.sector as usize).min(first.len());
        self.put(start as u64, &first[start..])?;
        self.flush()?;
        self.put(0, &first[..start])?;
        self.written += first.len() as u64;
        self.flush()?;
        for index in 0..head {
            self.check(index)?;
        }
        Ok(())
    }
}

/// Writes the image as `plan` says, reads every block back and compares it. `resume_from` is the
/// [`Step::block`] an earlier try got to while writing, or 0: what lies before it is read first and
/// only written again when it differs. `watch` is asked before every block; its error ends the
/// restore.
pub fn write(
    pages: &mut dyn Pages,
    target: &mut dyn Target,
    plan: &Plan,
    resume_from: u64,
    watch: &mut dyn FnMut(Step) -> Result<(), ApiError>,
) -> Result<(), WriteError> {
    let list = List::open(pages)?;
    let fits = list.parts == plan.parts
        && target.len() == plan.target_bytes
        && target.sector() == plan.sector;
    if !fits {
        return Err(WriteError::List);
    }
    let mut writer = Writer {
        list,
        target,
        plan,
        watch,
        written: 0,
        tables: false,
    };
    let mut done = writer.run(resume_from);
    // A disk that is not wholly what was backed up must not look like one that can be started.
    let differs = matches!(done, Err(WriteError::Differs { .. }));
    if done.is_err() && (writer.tables || differs) {
        let start = vec![0; 2 * plan.sector as usize];
        let zeroed = writer.put(0, &start).and_then(|()| writer.flush());
        if zeroed.is_err() {
            done = done.map_err(|cause| WriteError::Unwiped(Box::new(cause)));
        }
    }
    // Also after a failure: the system should not keep a table that is gone.
    let _ = writer.target.table_changed();
    done
}

/// Images and disks in memory for the tests here and on real disks.
#[cfg(test)]
pub mod memory {
    use std::collections::HashMap;

    use super::*;

    pub struct Image {
        pub pages: Vec<ImagePage>,
        pub chunks: HashMap<ChunkId, Bytes>,
    }

    impl Image {
        /// The image of `len` bytes that `read` hands out block by block, in pages of `per_page`.
        pub fn read(len: u64, per_page: usize, mut read: impl FnMut(u64, u32) -> Block2) -> Self {
            let parts = vec![ImagePart {
                len,
                sector: Some(512),
            }];
            let mut chunks = HashMap::new();
            let blocks: Vec<Block> = (0..len.div_ceil(BLOCK))
                .map(|index| {
                    let size = (len - index * BLOCK).min(BLOCK) as u32;
                    let Some(data) = read(index * BLOCK, size) else {
                        return Block::Zero;
                    };
                    let block = Block::of(&data);
                    if let Block::Chunk(id) = block {
                        chunks.insert(id, Bytes::from(data));
                    }
                    block
                })
                .collect();
            let pages = blocks
                .chunks(per_page)
                .enumerate()
                .map(|(number, blocks)| ImagePage {
                    page: number as u32,
                    parts: parts.clone(),
                    first: (number * per_page) as u64,
                    blocks: blocks.to_vec(),
                })
                .collect();
            Self { pages, chunks }
        }

        /// As one that was taken of a disk with sectors of this size, 512 until said.
        pub fn sectors(mut self, sector: Option<u32>) -> Self {
            for page in &mut self.pages {
                page.parts[0].sector = sector;
            }
            self
        }

        pub fn of(bytes: &[u8], per_page: usize) -> Self {
            Self::read(bytes.len() as u64, per_page, |at, len| {
                Some(bytes[at as usize..][..len as usize].to_vec())
            })
        }
    }

    /// The bytes of a block, or `None` for one that holds nothing in use.
    pub type Block2 = Option<Vec<u8>>;

    impl Pages for Image {
        fn page(&mut self, number: u32) -> Result<ImagePage, FetchError> {
            self.pages
                .get(number as usize)
                .cloned()
                .ok_or(FetchError::Damaged)
        }

        fn chunk(&mut self, page: &ImagePage, index: usize) -> Result<Bytes, FetchError> {
            let wanted = page.chunk_refs().get(index).map(|chunk| chunk.id);
            wanted
                .and_then(|id| self.chunks.get(&id).cloned())
                .ok_or(FetchError::Damaged)
        }
    }

    pub struct Disk {
        pub bytes: Vec<u8>,
        pub sector: u32,
        /// Every write as (place, length).
        pub writes: Vec<(u64, usize)>,
        /// A bit that the disk loses at this place.
        pub rotten: Option<u64>,
        /// Writes at this place fail, from the given number of writes there on.
        pub broken: Option<(u64, usize)>,
    }

    impl Disk {
        /// Full of what an earlier use left.
        pub fn new(len: usize, sector: u32) -> Self {
            Self {
                bytes: vec![0x5A; len],
                sector,
                writes: Vec::new(),
                rotten: None,
                broken: None,
            }
        }
    }

    impl Target for Disk {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }

        fn sector(&self) -> u32 {
            self.sector
        }

        fn write_at(&mut self, at: u64, bytes: &[u8]) -> io::Result<()> {
            let sector = u64::from(self.sector);
            assert_eq!((at % sector, bytes.len() as u64 % sector), (0, 0));
            if let Some((place, left)) = &mut self.broken {
                if *place == at {
                    match left.checked_sub(1) {
                        Some(fewer) => *left = fewer,
                        None => return Err(io::ErrorKind::Other.into()),
                    }
                }
            }
            self.writes.push((at, bytes.len()));
            self.bytes[at as usize..][..bytes.len()].copy_from_slice(bytes);
            if let Some(rotten) = self.rotten {
                if rotten >= at && rotten < at + bytes.len() as u64 {
                    self.bytes[rotten as usize] ^= 1;
                }
            }
            Ok(())
        }

        fn read_at(&mut self, at: u64, bytes: &mut [u8]) -> io::Result<()> {
            bytes.copy_from_slice(&self.bytes[at as usize..][..bytes.len()]);
            Ok(())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use hangar_backup_disk::testing::{gpt_disk_of, BASIC, EFI};

    use super::memory::{Disk, Image};
    use super::*;
    use crate::control::Halt;

    const MIB: usize = IMAGE_BLOCK_BYTES as usize;

    /// 24 MiB with two partitions, data in them and a stretch of zeros.
    fn source(sector: u32) -> Vec<u8> {
        let ss = u64::from(sector);
        let sectors = 24 * BLOCK / ss;
        let partitions = [
            (EFI, BLOCK / ss, 3 * BLOCK / ss - 1),
            (BASIC, 3 * BLOCK / ss, 22 * BLOCK / ss - 1),
        ];
        let mut bytes = gpt_disk_of(sector, sectors, &partitions);
        for (at, byte) in bytes.iter_mut().enumerate().take(12 * MIB).skip(MIB) {
            *byte = (at * 7 % 251) as u8;
        }
        bytes
    }

    fn go(_: Step) -> Result<(), ApiError> {
        Ok(())
    }

    fn restore(image: &mut Image, target: &mut Disk) -> Result<(), WriteError> {
        let plan = prepare(image, target.len(), target.sector)?;
        write(image, target, &plan, 0, &mut go)
    }

    fn head(disk: &[u8], sector: u32) -> &[u8] {
        &disk[..2 * sector as usize]
    }

    #[test]
    fn a_disk_of_the_same_size_comes_back_bit_for_bit_with_its_table_last() {
        for sector in [512, 4096] {
            let bytes = source(sector);
            let mut image = Image::of(&bytes, 5).sectors(Some(sector));
            let mut target = Disk::new(bytes.len(), sector);
            restore(&mut image, &mut target).unwrap();
            assert!(target.bytes == bytes);
            assert_eq!(target.writes.last(), Some(&(0, 2 * sector as usize)));
        }
    }

    #[test]
    fn a_larger_disk_gets_the_second_table_at_its_end_and_every_other_byte_of_the_image() {
        let bytes = source(512);
        let mut image = Image::of(&bytes, 7);
        let mut target = Disk::new(40 * MIB + 512, 512);
        restore(&mut image, &mut target).unwrap();
        let layout = |bytes: &[u8]| {
            Layout::read(&mut hangar_backup_disk::testing::Memory::new(
                bytes.to_vec(),
            ))
            .unwrap()
        };
        assert_eq!(layout(&target.bytes), layout(&bytes));
        assert_eq!(target.bytes[1024..bytes.len()], bytes[1024..]);
        let last = target.bytes.len() - 512;
        assert_eq!(&target.bytes[last..last + 8], b"EFI PART");
    }

    #[test]
    fn a_disk_that_is_too_small_or_of_other_sectors_is_not_touched() {
        let bytes = source(512);
        for (len, sector) in [(23 * MIB, 512), (24 * MIB, 4096), (32 * MIB, 4096)] {
            let mut target = Disk::new(len, sector);
            let error = restore(&mut Image::of(&bytes, 100), &mut target).unwrap_err();
            assert!(
                matches!(
                    error,
                    WriteError::TooSmall { .. } | WriteError::Sector { .. }
                ),
                "{error}"
            );
            assert!(target.writes.is_empty());
        }
    }

    #[test]
    fn an_image_of_unknown_or_other_sectors_is_refused_whatever_its_table_says() {
        // A master boot record and a file system this program does not know: nothing in the
        // bytes says how large a sector is.
        let mut bytes = vec![0u8; 8 * MIB];
        bytes[450] = 0x83;
        bytes[454..458].copy_from_slice(&256u32.to_le_bytes());
        bytes[458..462].copy_from_slice(&256u32.to_le_bytes());
        bytes[510..512].copy_from_slice(&[0x55, 0xAA]);
        for (measured, target, fits) in [
            (Some(4096), 512, false),
            (Some(4096), 4096, true),
            (Some(512), 4096, false),
            (None, 512, false),
            (None, 4096, false),
        ] {
            let mut image = Image::of(&bytes, 100).sectors(measured);
            let planned = prepare(&mut image, bytes.len() as u64, target);
            match planned {
                Ok(_) => assert!(fits, "{measured:?} onto {target}"),
                Err(error) => {
                    assert!(
                        !fits && matches!(error, WriteError::Sector { .. }),
                        "{error}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_second_table_that_begins_inside_the_image_is_written_whole() {
        let sectors = 24 * BLOCK / 512;
        let partitions: Vec<_> = (0..20)
            .map(|index| (BASIC, 2048 * (index + 1), 2048 * (index + 2) - 1))
            .collect();
        let bytes = gpt_disk_of(512, sectors, &partitions);
        let mut target = Disk::new(bytes.len() + 16 * 1024, 512);
        restore(&mut Image::of(&bytes, 100), &mut target).unwrap();
        // The header in the last sector and the list of the partitions before it.
        let end = target.bytes.len();
        let header = &target.bytes[end - 512..];
        assert_eq!(&header[..8], b"EFI PART");
        let list = u64::from_le_bytes(header[72..80].try_into().unwrap()) as usize * 512;
        assert!(list < bytes.len() && list + 128 * 128 > bytes.len());
        assert_eq!(
            target.bytes[list..list + 128 * 128],
            target.bytes[1024..1024 + 128 * 128]
        );
    }

    #[test]
    fn a_failure_after_the_tables_are_written_leaves_the_first_two_sectors_empty() {
        let bytes = source(512);
        // Wiping and writing the table put two things at the start of the disk; the third is
        // taking it away again.
        for (writes_at_start, unwiped) in [(3, false), (2, true)] {
            let mut target = Disk::new(bytes.len(), 512);
            target.broken = Some((0, writes_at_start));
            let mut image = Image::of(&bytes, 100);
            let plan = prepare(&mut image, target.len(), 512).unwrap();
            let ended = write(
                &mut image,
                &mut target,
                &plan,
                0,
                &mut |step| match step.phase == Phase::Checking && step.block == 0 {
                    true => Err(ApiError::Halted(Halt::Cancelled)),
                    false => Ok(()),
                },
            );
            match unwiped {
                false => {
                    assert!(matches!(ended, Err(WriteError::Stopped(_))));
                    assert!(head(&target.bytes, 512).iter().all(|byte| *byte == 0));
                }
                true => assert!(matches!(ended, Err(WriteError::Unwiped(_)))),
            }
        }
    }

    #[test]
    fn a_restore_that_breaks_off_leaves_no_partition_table_and_goes_on_from_there() {
        let bytes = source(512);
        let mut image = Image::of(&bytes, 4);
        let plan = prepare(&mut image, bytes.len() as u64, 512).unwrap();
        for (phase, stop_at) in [(Phase::Writing, 9), (Phase::Checking, 20)] {
            let mut target = Disk::new(bytes.len(), 512);
            let mut resume = 0;
            let ended = write(&mut image, &mut target, &plan, 0, &mut |step| {
                if step.phase == Phase::Writing {
                    resume = step.block;
                }
                match step.phase == phase && step.block == stop_at {
                    true => Err(ApiError::Halted(Halt::Cancelled)),
                    false => Ok(()),
                }
            });
            assert!(matches!(ended, Err(WriteError::Stopped(_))));
            assert!(head(&target.bytes, 512).iter().all(|byte| *byte == 0));
            assert!(
                target.bytes[bytes.len() - 512..]
                    .iter()
                    .all(|byte| *byte == 0)
                    || resume > 20
            );
            // One block written before is damaged meanwhile: it is noticed and written again.
            target.bytes[4 * MIB + 3] ^= 1;
            target.writes.clear();
            write(&mut image, &mut target, &plan, resume, &mut go).unwrap();
            assert!(target.bytes == bytes);
            assert!(target.writes.contains(&(4 * BLOCK, MIB)));
            assert!(!target.writes.contains(&(5 * BLOCK, MIB)));
        }
    }

    #[test]
    fn a_disk_that_loses_a_bit_fails_the_check_and_gets_no_table() {
        let bytes = source(512);
        for rotten in [5 * BLOCK + 9, 0] {
            let mut target = Disk::new(bytes.len(), 512);
            target.rotten = Some(rotten + 600);
            let ended = restore(&mut Image::of(&bytes, 100), &mut target);
            assert!(matches!(ended, Err(WriteError::Differs { .. })));
            assert!(target.bytes[..512].iter().all(|byte| *byte == 0));
        }
    }

    #[test]
    fn a_chunk_that_is_not_what_the_list_names_is_not_written() {
        let bytes = source(512);
        let mut image = Image::of(&bytes, 100);
        for chunk in image.chunks.values_mut() {
            let mut wrong = chunk.to_vec();
            wrong[0] ^= 1;
            *chunk = wrong.into();
        }
        let mut target = Disk::new(bytes.len(), 512);
        let ended = restore(&mut image, &mut target);
        assert!(matches!(ended, Err(WriteError::Fetch(FetchError::Damaged))));
        assert!(target.writes.is_empty());
    }
}
