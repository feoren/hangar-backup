//! Reading chunks and pages back.

use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind};

use super::error::StoreError;
use super::objects::Objects;
use super::turns::blocking;
use super::{ObjectError, ObjectName, Store};

impl Store {
    pub async fn chunk(&self, id: ChunkId) -> Result<Vec<u8>, StoreError> {
        let chunks = self.chunks.clone();
        self.work(move || Ok(chunks.get(&chunks.name_of(&id))?))
            .await
    }

    /// A chunk for a device, in its turn. Whether it may have it is for the caller to know.
    pub async fn chunk_for(&self, device: i64, id: ChunkId) -> Result<Vec<u8>, StoreError> {
        let turn = self.turn(device).await?;
        let chunks = self.chunks.clone();
        blocking(move || {
            let _turn = turn;
            Ok(chunks.get(&chunks.name_of(&id))?)
        })
        .await
    }

    /// One page of a snapshot's file list, `None` after the last one.
    pub async fn page(&self, snapshot: i64, page: u32) -> Result<Option<Vec<Entry>>, StoreError> {
        match self.db.page(snapshot, page).await? {
            Some(name) => Ok(Some(self.read_page(snapshot, name).await?)),
            None => Ok(None),
        }
    }

    /// As [`Store::page`], for a device in its turn.
    pub async fn page_for(
        &self,
        device: i64,
        snapshot: i64,
        page: u32,
    ) -> Result<Option<Vec<Entry>>, StoreError> {
        let turn = self.turn(device).await?;
        let Some(name) = self.db.page(snapshot, page).await? else {
            return Ok(None);
        };
        let pages = self.pages.clone();
        blocking(move || {
            let _turn = turn;
            read_page(&pages, snapshot, name).map(Some)
        })
        .await
    }

    /// One page of the block list of an image snapshot, `None` after the last one.
    pub async fn image_page(
        &self,
        snapshot: i64,
        page: u32,
    ) -> Result<Option<ImagePage>, StoreError> {
        let Some(name) = self.db.page(snapshot, page).await? else {
            return Ok(None);
        };
        match self.read_listing(snapshot, name).await? {
            Listing::Image(page) => Ok(Some(page)),
            Listing::Files(_) => Err(StoreError::WrongList),
        }
    }

    /// As [`Store::image_page`], for a device in its turn.
    pub async fn image_page_for(
        &self,
        device: i64,
        snapshot: i64,
        page: u32,
    ) -> Result<Option<ImagePage>, StoreError> {
        let turn = self.turn(device).await?;
        let Some(name) = self.db.page(snapshot, page).await? else {
            return Ok(None);
        };
        let pages = self.pages.clone();
        let listing = blocking(move || {
            let _turn = turn;
            read_listing(&pages, snapshot, name)
        })
        .await?;
        match listing {
            Listing::Image(page) => Ok(Some(page)),
            Listing::Files(_) => Err(StoreError::WrongList),
        }
    }

    pub(super) async fn read_page(
        &self,
        snapshot: i64,
        name: ObjectName,
    ) -> Result<Vec<Entry>, StoreError> {
        let pages = self.pages.clone();
        self.work(move || read_page(&pages, snapshot, name)).await
    }

    /// A page of either kind, for what only needs the chunks it names.
    pub(super) async fn read_listing(
        &self,
        snapshot: i64,
        name: ObjectName,
    ) -> Result<Listing, StoreError> {
        let pages = self.pages.clone();
        self.work(move || read_listing(&pages, snapshot, name))
            .await
    }
}

/// The files of a page, which retention goes by. Folders and links do not count.
pub(super) fn count_files(entries: &[Entry]) -> u32 {
    let files = entries
        .iter()
        .filter(|entry| matches!(entry.kind, EntryKind::File { .. }));
    u32::try_from(files.count()).unwrap_or(u32::MAX)
}

/// A stored page: the entries of a file list, or the blocks of an image.
pub(super) enum Listing {
    Files(Vec<Entry>),
    Image(ImagePage),
}

impl Listing {
    /// The chunks it names, each with its length.
    pub(super) fn refs(self) -> Vec<ChunkRef> {
        match self {
            Self::Files(entries) => entries
                .into_iter()
                .filter_map(|entry| match entry.kind {
                    EntryKind::File { chunks, .. } => Some(chunks),
                    EntryKind::Directory | EntryKind::Symlink { .. } => None,
                })
                .flatten()
                .collect(),
            Self::Image(page) => page.chunk_refs(),
        }
    }

    /// What retention counts: files, or the blocks of an image.
    pub(super) fn count(&self) -> u32 {
        match self {
            Self::Files(entries) => count_files(entries),
            Self::Image(page) => u32::try_from(page.blocks.len()).unwrap_or(u32::MAX),
        }
    }
}

pub(super) fn read_listing(
    pages: &Objects,
    snapshot: i64,
    name: ObjectName,
) -> Result<Listing, StoreError> {
    let read = || parse_listing(&pages.get(&name)?).ok_or(ObjectError::Damaged(name));
    read().map_err(|source| StoreError::FileList { snapshot, source })
}

pub(super) fn parse_listing(plain: &[u8]) -> Option<Listing> {
    // A file list is a JSON array and a block list an object: look before parsing, so that neither
    // is first read into a form of its own.
    let first = plain.iter().find(|byte| !byte.is_ascii_whitespace());
    match first? {
        b'[' => serde_json::from_slice(plain).map(Listing::Files).ok(),
        b'{' => serde_json::from_slice(plain).map(Listing::Image).ok(),
        _ => None,
    }
}

/// The entries of a file list. An image has none.
pub(super) fn read_page(
    pages: &Objects,
    snapshot: i64,
    name: ObjectName,
) -> Result<Vec<Entry>, StoreError> {
    match read_listing(pages, snapshot, name)? {
        Listing::Files(entries) => Ok(entries),
        Listing::Image(_) => Err(StoreError::ImageSnapshot(snapshot)),
    }
}
