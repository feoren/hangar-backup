//! What takes most room in a backup. The size of a folder stands nowhere, so everything in it is
//! read and added up; with millions of files that takes longer than a request may, and the next one
//! goes on where this one ended.

use std::cmp::Reverse;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use hangar_backup_protocol::ease::{LargeFolders, LargeItem};
use hangar_backup_protocol::{compare_paths, is_below, Entry, EntryKind};

use super::compare::List;
use super::{Store, StoreError};

/// In one answer.
const MAX_ITEMS: usize = 50;
/// Pages read before others get their turn, and after which the sums are kept.
const PAGES_A_TURN: usize = 50;
/// Sums that are kept in memory, finished or not. Each names up to 51 paths.
const MAX_KEPT: usize = 16;

/// The sums of a backup, or of a folder in it, as far as it is read.
#[derive(Debug, Clone)]
pub(super) struct Sums {
    snapshot: i64,
    folder: Option<String>,
    /// The folder whose contents are told: the one asked for, or the source the list is at.
    root: Option<String>,
    /// What is being added up.
    item: Option<LargeItem>,
    /// The largest so far, the largest first.
    items: Vec<LargeItem>,
    total_bytes: u64,
    /// The next page of the list.
    page: usize,
    done: bool,
}

/// The sums somebody asked for last, the newest at the end. Only in memory: they name folders.
pub(super) type Kept = VecDeque<Sums>;

impl Sums {
    fn new(snapshot: i64, folder: Option<&str>) -> Self {
        Self {
            snapshot,
            folder: folder.map(str::to_owned),
            root: None,
            item: None,
            items: Vec::new(),
            total_bytes: 0,
            page: 0,
            done: false,
        }
    }

    fn is_of(&self, snapshot: i64, folder: Option<&str>) -> bool {
        self.snapshot == snapshot && self.folder.as_deref() == folder
    }

    /// Takes the next entry in. `false` when it lies behind the folder asked for.
    fn add(&mut self, entry: Entry) -> bool {
        let bytes = match &entry.kind {
            EntryKind::File { size, .. } => Some(*size),
            _ => None,
        };
        let inside = |folder: &String| is_below(&entry.path, folder);
        if !self.root.as_ref().is_some_and(inside) {
            if self.root.is_some() && self.folder.is_some() {
                return false;
            }
            // A source of its own. One that is a file is told itself.
            self.close();
            if entry.kind == EntryKind::Directory {
                self.root = Some(entry.path);
                return true;
            }
            self.root = None;
        } else if self.item.as_ref().is_some_and(|item| inside(&item.path)) {
            if let (Some(item), Some(bytes)) = (&mut self.item, bytes) {
                item.bytes = item.bytes.saturating_add(bytes);
                item.files += 1;
                self.total_bytes = self.total_bytes.saturating_add(bytes);
            }
            return true;
        }
        self.close();
        let is_folder = entry.kind == EntryKind::Directory;
        // A link takes no room.
        if is_folder || bytes.is_some() {
            let bytes = bytes.unwrap_or(0);
            self.total_bytes = self.total_bytes.saturating_add(bytes);
            self.item = Some(LargeItem {
                path: entry.path,
                is_folder,
                bytes,
                files: u64::from(!is_folder),
            });
        }
        true
    }

    /// Ends the item that is being added up.
    fn close(&mut self) {
        let Some(item) = self.item.take() else {
            return;
        };
        let at = self
            .items
            .partition_point(|other| Reverse(other.bytes) <= Reverse(item.bytes));
        if at < MAX_ITEMS {
            self.items.insert(at, item);
            self.items.truncate(MAX_ITEMS);
        }
    }
}

impl Store {
    /// What takes most room directly in `folder`, or in the sources of the backup. `None` when that
    /// took longer than `limit`: the same question again goes on from there.
    pub async fn large(
        &self,
        snapshot: i64,
        folder: Option<&str>,
        limit: Duration,
    ) -> Result<Option<LargeFolders>, StoreError> {
        let begin = Instant::now();
        let mut tx = self.db.pool.begin().await?;
        let mut list = List::open(self, &mut tx, snapshot).await?;
        drop(tx);
        let mut sums = self
            .kept_sums()
            .iter()
            .find(|sums| sums.is_of(snapshot, folder))
            .cloned()
            .unwrap_or_else(|| Sums::new(snapshot, folder));
        if !sums.done {
            let mut first = true;
            while !sums.done {
                if !first && begin.elapsed() > limit {
                    return Ok(None);
                }
                let _turn = self
                    .searches
                    .acquire()
                    .await
                    .map_err(|_| StoreError::Stopping)?;
                if first {
                    begin_at(&mut list, &mut sums).await?;
                    first = false;
                }
                for _ in 0..PAGES_A_TURN {
                    let Some(entries) = list.take_page().await? else {
                        sums.done = true;
                        break;
                    };
                    if !entries.into_iter().all(|entry| sums.add(entry)) {
                        sums.done = true;
                        break;
                    }
                }
                if sums.done {
                    sums.close();
                }
                sums.page = list.position();
                self.keep_sums(&sums);
            }
        }
        Ok(Some(LargeFolders {
            snapshot_id: snapshot,
            items: sums.items,
            total_bytes: sums.total_bytes,
        }))
    }

    fn kept_sums(&self) -> std::sync::MutexGuard<'_, Kept> {
        // Every change is a single step, so a panic leaves nothing half done.
        self.sums
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn keep_sums(&self, sums: &Sums) {
        let mut kept = self.kept_sums();
        let of_other = |other: &Sums| !other.is_of(sums.snapshot, sums.folder.as_deref());
        // Somebody who asks for the same may be further.
        if kept
            .iter()
            .any(|other| !of_other(other) && (other.done, other.page) > (sums.done, sums.page))
        {
            return;
        }
        kept.retain(of_other);
        if kept.len() >= MAX_KEPT {
            kept.pop_front();
        }
        kept.push_back(sums.clone());
    }
}

/// Goes to where the sums are, or to the folder they are about.
async fn begin_at(list: &mut List<'_>, sums: &mut Sums) -> Result<(), StoreError> {
    if sums.page > 0 {
        list.skip(sums.page);
        return Ok(());
    }
    let Some(folder) = sums.folder.clone() else {
        return Ok(());
    };
    list.seek(&|path: &str| compare_paths(path, &folder).is_lt())
        .await?;
    match list.next().await? {
        Some(entry) if entry.path == folder && entry.kind == EntryKind::Directory => {
            sums.root = Some(folder);
            Ok(())
        }
        _ => Err(StoreError::NotListed),
    }
}
