//! What a device reads for a restore: exactly the part of the snapshot its open order names, and
//! nothing once the order is answered or withdrawn.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::admin::RestoreProgress;
use hangar_backup_protocol::agent::{select, EntryPageResponse, RestoreCount, RestoreOrder};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::proof::ReadTicket;
use hangar_backup_protocol::{compare_paths, ChunkId, Entry, EntryKind};

use crate::commands::{Commands, Opened, COMMAND_LIFE_MS};
use crate::jobs::JobsError;
use crate::store::{Store, StoreError};

/// Pages looked at for one answer. Who restores one file of a million should not be handed every
/// page without it, and no request should take minutes.
const MAX_PAGES: u32 = 50;

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error(transparent)]
    Order(#[from] JobsError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the order does not include this")]
    NotIncluded,
    #[error("the image has no such page")]
    NoPage,
}

/// The chunks of the page a device is at. A device goes through one page after the other, so one
/// is enough.
struct Allowed {
    command: i64,
    page: u32,
    chunks: Arc<HashSet<ChunkId>>,
}

/// How many restores' progress is held at once; a device does one restore at a time.
const MAX_LIVE: usize = 1000;

/// How much a restore takes, as far as the server has counted it.
#[derive(Clone, Copy)]
enum Totals {
    Counting,
    Known {
        files: u64,
        bytes: u64,
    },
    /// The file list could not be read through.
    Unknown,
}

/// What a restore that runs has told. Only in memory: it is gone with the restore.
struct Live {
    device: i64,
    count: RestoreCount,
    totals: Totals,
    updated_ms: i64,
}

#[derive(Default)]
pub struct Restores {
    allowed: Mutex<HashMap<i64, Allowed>>,
    live: Mutex<HashMap<i64, Live>>,
}

impl Restores {
    fn allowed(&self) -> MutexGuard<'_, HashMap<i64, Allowed>> {
        self.allowed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next page from `page` on that has anything for the order.
    pub async fn entries(
        &self,
        store: &Store,
        commands: &Commands,
        device: i64,
        command: i64,
        page: u32,
        tickets: &[ReadTicket],
    ) -> Result<EntryPageResponse, RestoreError> {
        let order = match commands.opened(device, command, tickets).await? {
            Opened::Files(order) => order,
            // All on one page: they are few, and only what was proven of the list goes out.
            Opened::Trial(mut entries) => {
                entries.sort_unstable_by(|a, b| compare_paths(&a.path, &b.path));
                entries.retain(|_| page == 0);
                return Ok(EntryPageResponse {
                    page,
                    entries,
                    next_page: None,
                });
            }
            Opened::Image(_) => return Err(JobsError::Over.into()),
        };
        let nothing = |page, next_page| EntryPageResponse {
            page,
            entries: Vec::new(),
            next_page,
        };
        for at in page..page.saturating_add(MAX_PAGES) {
            let entries = match store.page_for(device, order.snapshot_id, at).await {
                Ok(Some(entries)) => needed(&order, entries),
                Ok(None) => return Ok(nothing(at, None)),
                // The device asks for this one by itself and hears that it is damaged.
                Err(_) if at > page => return Ok(nothing(at - 1, Some(at))),
                Err(error) => return Err(error.into()),
            };
            if !entries.is_empty() {
                self.allow(device, command, at, &entries);
                return Ok(EntryPageResponse {
                    page: at,
                    entries,
                    next_page: Some(at + 1),
                });
            }
        }
        let next = page.saturating_add(MAX_PAGES);
        Ok(nothing(next - 1, Some(next)))
    }

    /// One page of the block list of the image an open order names. The device goes through the
    /// pages one after the other, and fetches the chunks of the page it holds.
    pub async fn image_page(
        &self,
        store: &Store,
        commands: &Commands,
        device: i64,
        command: i64,
        page: u32,
    ) -> Result<ImagePage, RestoreError> {
        let order = commands.image_restore(device, command).await?;
        let image = store
            .image_page_for(device, order.snapshot_id, page)
            .await?
            .ok_or(RestoreError::NoPage)?;
        self.allow_chunks(device, command, page, chunks_of_image(&image));
        Ok(image)
    }

    fn allow(
        &self,
        device: i64,
        command: i64,
        page: u32,
        entries: &[Entry],
    ) -> Arc<HashSet<ChunkId>> {
        self.allow_chunks(device, command, page, chunks_of_files(entries))
    }

    fn allow_chunks(
        &self,
        device: i64,
        command: i64,
        page: u32,
        chunks: HashSet<ChunkId>,
    ) -> Arc<HashSet<ChunkId>> {
        let chunks = Arc::new(chunks);
        let allowed = Allowed {
            command,
            page,
            chunks: chunks.clone(),
        };
        self.allowed().insert(device, allowed);
        chunks
    }

    /// A chunk that the order needs for a file on `page`.
    #[allow(clippy::too_many_arguments)]
    pub async fn chunk(
        &self,
        store: &Store,
        commands: &Commands,
        device: i64,
        command: i64,
        page: u32,
        id: ChunkId,
        tickets: &[ReadTicket],
    ) -> Result<Vec<u8>, RestoreError> {
        // Asked every time: an answered or withdrawn order ends the access at once.
        let opened = commands.opened(device, command, tickets).await?;
        // Not remembered: with every file that is proven there are more.
        if let Opened::Trial(entries) = &opened {
            if !chunks_of_files(entries).contains(&id) {
                return Err(RestoreError::NotIncluded);
            }
            return Ok(store.chunk_for(device, id).await?);
        }
        let known = self
            .allowed()
            .get(&device)
            .filter(|allowed| allowed.command == command && allowed.page == page)
            .map(|allowed| allowed.chunks.clone());
        let chunks = match (known, opened) {
            (Some(chunks), _) => chunks,
            (None, Opened::Trial(_)) => return Err(RestoreError::NotIncluded),
            (None, Opened::Files(order)) => {
                let entries = store.page_for(device, order.snapshot_id, page).await?;
                let entries = needed(&order, entries.ok_or(RestoreError::NotIncluded)?);
                self.allow(device, command, page, &entries)
            }
            (None, Opened::Image(order)) => {
                let image = store
                    .image_page_for(device, order.snapshot_id, page)
                    .await?;
                let image = image.ok_or(RestoreError::NotIncluded)?;
                self.allow_chunks(device, command, page, chunks_of_image(&image))
            }
        };
        if !chunks.contains(&id) {
            return Err(RestoreError::NotIncluded);
        }
        Ok(store.chunk_for(device, id).await?)
    }

    /// Called when a device has answered or is gone: nothing more to remember.
    pub fn forget(&self, device: i64) {
        self.allowed().remove(&device);
        self.live().retain(|_, live| live.device != device);
    }

    /// Called when the admin withdraws a command.
    pub fn forget_command(&self, command: i64) {
        self.live().remove(&command);
    }

    fn live(&self) -> MutexGuard<'_, HashMap<i64, Live>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes how far a device is. `true` when the file list is to be counted now, which the
    /// caller does with [`Restores::count`]; that happens once per restore.
    pub fn note(&self, device: i64, command: i64, count: RestoreCount, now_ms: i64) -> bool {
        let mut live = self.live();
        // What a device that never answered left behind.
        live.retain(|_, held| now_ms - held.updated_ms < COMMAND_LIFE_MS);
        if let Some(held) = live.get_mut(&command) {
            if held.device == device {
                held.count = count;
                held.updated_ms = now_ms;
            }
            return false;
        }
        if live.len() >= MAX_LIVE {
            return false;
        }
        let totals = Totals::Counting;
        let held = Live {
            device,
            count,
            totals,
            updated_ms: now_ms,
        };
        live.insert(command, held);
        true
    }

    /// How far an open restore is, when its agent has said.
    pub fn progress(&self, command: i64) -> Option<RestoreProgress> {
        let live = self.live();
        let held = live.get(&command)?;
        let (total_files, total_bytes) = match held.totals {
            Totals::Known { files, bytes } => (Some(files), Some(bytes)),
            Totals::Counting | Totals::Unknown => (None, None),
        };
        Some(RestoreProgress {
            files: held.count.files,
            bytes: held.count.bytes,
            kept: held.count.kept,
            failed: held.count.failed,
            total_files,
            total_bytes,
        })
    }

    /// Reads the file list through once for what the order takes: files and links, and the size
    /// of the files. Stops when the restore is over.
    pub async fn count(&self, store: &Store, command: i64, order: &RestoreOrder) {
        let (mut files, mut bytes) = (0u64, 0u64);
        let mut page = 0;
        let totals = loop {
            if !self.live().contains_key(&command) {
                return;
            }
            match store.page(order.snapshot_id, page).await {
                Ok(Some(entries)) => {
                    for entry in entries
                        .iter()
                        .filter(|entry| select(&order.paths, entry).is_some())
                    {
                        match &entry.kind {
                            EntryKind::File { size, .. } => {
                                files += 1;
                                bytes = bytes.saturating_add(*size);
                            }
                            EntryKind::Symlink { .. } => files += 1,
                            EntryKind::Directory => {}
                        }
                    }
                    page += 1;
                }
                Ok(None) => break Totals::Known { files, bytes },
                Err(error) => {
                    eprintln!("error: counting a restore: {error}");
                    break Totals::Unknown;
                }
            }
        };
        if let Some(held) = self.live().get_mut(&command) {
            held.totals = totals;
        }
    }
}

pub(crate) fn chunks_of_image(page: &ImagePage) -> HashSet<ChunkId> {
    page.chunk_refs()
        .into_iter()
        .map(|chunk| chunk.id)
        .collect()
}

fn chunks_of_files(entries: &[Entry]) -> HashSet<ChunkId> {
    entries
        .iter()
        .filter_map(|entry| match &entry.kind {
            EntryKind::File { chunks, .. } => Some(chunks),
            EntryKind::Directory | EntryKind::Symlink { .. } => None,
        })
        .flatten()
        .map(|chunk| chunk.id)
        .collect()
}

fn needed(order: &RestoreOrder, mut entries: Vec<Entry>) -> Vec<Entry> {
    entries.retain(|entry| select(&order.paths, entry).is_some());
    entries
}
