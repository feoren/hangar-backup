//! The bytes of a stored image at any place: blocks are fetched when they are asked for, and the
//! last few stay in memory.

use std::io;
use std::sync::Arc;
use std::time::Instant;

use hangar_backup_disk::ReadAt;
use hangar_backup_protocol::image::{Block, ImagePage, IMAGE_BLOCK_BYTES, MAX_IMAGE_PAGE_BLOCKS};
use tokio::runtime::Handle;

use crate::app::App;
use crate::store::{ObjectError, StoreError};

const BLOCK: u64 = IMAGE_BLOCK_BYTES as u64;
/// Blocks kept by one reader, 1 MiB each: the file table and the data are read by turns.
const MAX_KEPT_BLOCKS: usize = 16;
/// Pages kept by one reader, about 600 KiB each; one covers 16 GiB.
const MAX_KEPT_PAGES: usize = 4;

/// Where the blocks come from.
pub trait Blocks: Send {
    /// Of the whole image, in bytes.
    fn bytes(&self) -> u64;

    /// `None` for zeros. Every block but the last has [`IMAGE_BLOCK_BYTES`].
    fn block(&mut self, number: u64) -> Result<Option<Vec<u8>>, StoreError>;
}

/// The image of a snapshot. Only for a thread that may block.
pub struct Stored {
    app: Arc<App>,
    runtime: Handle,
    snapshot: i64,
    bytes: u64,
    /// The last used one first.
    pages: Vec<ImagePage>,
}

impl Stored {
    pub fn open(app: Arc<App>, runtime: Handle, snapshot: i64) -> Result<Self, StoreError> {
        let first = runtime
            .block_on(app.store.image_page(snapshot, 0))?
            .ok_or(StoreError::Incomplete(snapshot))?;
        let bytes = first.parts.iter().map(|part| part.len).sum();
        Ok(Self {
            app,
            runtime,
            snapshot,
            bytes,
            pages: vec![first],
        })
    }

    /// Makes the page with this block the first one kept.
    fn turn_to(&mut self, number: u64) -> Result<(), StoreError> {
        let holds = |page: &ImagePage| {
            number >= page.first && number - page.first < page.blocks.len() as u64
        };
        if let Some(at) = self.pages.iter().position(holds) {
            self.pages[..=at].rotate_right(1);
            return Ok(());
        }
        // Pages are full but for the last one. A shorter one is allowed, though, so the block may
        // stand on any later page up to the one with its own number.
        let mut from = number / MAX_IMAGE_PAGE_BLOCKS as u64;
        let mut to = number;
        let mut probe = from;
        while from <= to {
            let page = u32::try_from(probe).map_err(|_| StoreError::Incomplete(self.snapshot))?;
            let read = self.app.store.image_page(self.snapshot, page);
            match self.runtime.block_on(read)? {
                Some(page) if holds(&page) => {
                    self.pages.truncate(MAX_KEPT_PAGES - 1);
                    self.pages.insert(0, page);
                    return Ok(());
                }
                Some(page) if page.first <= number => from = probe + 1,
                _ if probe == 0 => break,
                _ => to = probe - 1,
            }
            probe = from + to.saturating_sub(from) / 2;
        }
        Err(StoreError::Incomplete(self.snapshot))
    }
}

impl Blocks for Stored {
    fn bytes(&self) -> u64 {
        self.bytes
    }

    fn block(&mut self, number: u64) -> Result<Option<Vec<u8>>, StoreError> {
        if *self.app.stopping.borrow() {
            return Err(StoreError::Stopping);
        }
        self.turn_to(number)?;
        let page = &self.pages[0];
        match page.blocks[(number - page.first) as usize] {
            Block::Zero => Ok(None),
            Block::Chunk(id) => self.runtime.block_on(self.app.store.chunk(id)).map(Some),
        }
    }
}

/// Why nothing more can be read, as opposed to what is written in the image.
#[derive(Debug)]
pub enum Failure {
    Store(StoreError),
    /// The time for the question is over.
    Late,
    /// Nobody waits for the answer any more.
    Gone,
}

/// Says why to stop reading, if there is a reason. Asked often, also while nothing is fetched.
pub type Watch = Box<dyn FnMut() -> Option<Failure> + Send>;
/// Pieces read between two questions. Each is one block at most.
const READS_PER_WATCH: u32 = 64;

pub struct Disk {
    blocks: Box<dyn Blocks>,
    /// The last used one first.
    kept: Vec<(u64, Option<Vec<u8>>)>,
    deadline: Option<Instant>,
    watch: Option<Watch>,
    reads: u32,
    /// The first one. What reads through an [`io::Error`] only sees that there was one.
    failure: Option<Failure>,
}

impl Disk {
    /// Without a deadline whoever reads has to end by itself.
    pub fn new(blocks: Box<dyn Blocks>, deadline: Option<Instant>) -> Self {
        Self {
            blocks,
            kept: Vec::with_capacity(MAX_KEPT_BLOCKS),
            deadline,
            watch: None,
            reads: 0,
            failure: None,
        }
    }

    pub fn watched_by(mut self, watch: Watch) -> Self {
        self.watch = Some(watch);
        self
    }

    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    pub fn has_failed(&self) -> bool {
        self.failure.is_some()
    }

    pub fn take_failure(&mut self) -> Option<Failure> {
        self.failure.take()
    }

    fn fail(&mut self, failure: Failure) -> io::Error {
        self.failure.get_or_insert(failure);
        io::Error::other("the image cannot be read any further")
    }

    /// All of `out`, or an error.
    pub fn read_into(&mut self, mut at: u64, mut out: &mut [u8]) -> io::Result<()> {
        let end = at.checked_add(out.len() as u64);
        if end.is_none_or(|end| end > self.len()) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        while !out.is_empty() {
            let (number, from) = (at / BLOCK, (at % BLOCK) as usize);
            let len = out.len().min(IMAGE_BLOCK_BYTES as usize - from);
            let (now, rest) = out.split_at_mut(len);
            match self.turn_to(number)? {
                Some(bytes) => now.copy_from_slice(&bytes[from..from + len]),
                None => now.fill(0),
            }
            at += len as u64;
            out = rest;
        }
        Ok(())
    }

    fn turn_to(&mut self, number: u64) -> io::Result<Option<&[u8]>> {
        // Also without anything to fetch: a damaged image can send a reader round in circles.
        if self.deadline.is_some_and(|end| Instant::now() > end) {
            return Err(self.fail(Failure::Late));
        }
        if self.reads.is_multiple_of(READS_PER_WATCH) {
            if let Some(failure) = self.watch.as_mut().and_then(|watch| watch()) {
                return Err(self.fail(failure));
            }
        }
        self.reads = self.reads.wrapping_add(1);
        if let Some(at) = self.kept.iter().position(|(kept, _)| *kept == number) {
            self.kept[..=at].rotate_right(1);
        } else {
            let bytes = match self.blocks.block(number) {
                Ok(bytes) => bytes,
                Err(error) => return Err(self.fail(Failure::Store(error))),
            };
            let len = (self.len() - number * BLOCK).min(BLOCK);
            if bytes
                .as_ref()
                .is_some_and(|bytes| bytes.len() as u64 != len)
            {
                let error = StoreError::Object(ObjectError::Mismatch);
                return Err(self.fail(Failure::Store(error)));
            }
            self.kept.truncate(MAX_KEPT_BLOCKS - 1);
            self.kept.insert(0, (number, bytes));
        }
        Ok(self.kept[0].1.as_deref())
    }
}

impl ReadAt for Disk {
    fn len(&self) -> u64 {
        self.blocks.bytes()
    }

    fn read_at(&mut self, at: u64, len: u32) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; len as usize];
        self.read_into(at, &mut bytes)?;
        Ok(bytes)
    }
}
