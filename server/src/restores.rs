//! What a device reads for a restore: exactly the part of the snapshot its open order names, and
//! nothing once the order is answered or withdrawn.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::agent::{select, EntryPageResponse, RestoreOrder};
use hangar_backup_protocol::{ChunkId, Entry, EntryKind};

use crate::commands::Commands;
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
}

/// The chunks of the page a device is at. A device goes through one page after the other, so one
/// is enough.
struct Allowed {
    command: i64,
    page: u32,
    chunks: Arc<HashSet<ChunkId>>,
}

#[derive(Default)]
pub struct Restores {
    allowed: Mutex<HashMap<i64, Allowed>>,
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
    ) -> Result<EntryPageResponse, RestoreError> {
        let order = commands.restore(device, command).await?;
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

    fn allow(
        &self,
        device: i64,
        command: i64,
        page: u32,
        entries: &[Entry],
    ) -> Arc<HashSet<ChunkId>> {
        let chunks: HashSet<ChunkId> = entries
            .iter()
            .filter_map(|entry| match &entry.kind {
                EntryKind::File { chunks, .. } => Some(chunks),
                EntryKind::Directory | EntryKind::Symlink { .. } => None,
            })
            .flatten()
            .map(|chunk| chunk.id)
            .collect();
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
    pub async fn chunk(
        &self,
        store: &Store,
        commands: &Commands,
        device: i64,
        command: i64,
        page: u32,
        id: ChunkId,
    ) -> Result<Vec<u8>, RestoreError> {
        // Asked every time: an answered or withdrawn order ends the access at once.
        let order = commands.restore(device, command).await?;
        let known = self
            .allowed()
            .get(&device)
            .filter(|allowed| allowed.command == command && allowed.page == page)
            .map(|allowed| allowed.chunks.clone());
        let chunks = match known {
            Some(chunks) => chunks,
            None => {
                let entries = store.page_for(device, order.snapshot_id, page).await?;
                let entries = needed(&order, entries.ok_or(RestoreError::NotIncluded)?);
                self.allow(device, command, page, &entries)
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
    }
}

fn needed(order: &RestoreOrder, mut entries: Vec<Entry>) -> Vec<Entry> {
    entries.retain(|entry| select(&order.paths, entry).is_some());
    entries
}
