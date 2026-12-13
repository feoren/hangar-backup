//! Looking into a snapshot without reading all of its file list. The list is sorted by
//! `compare_paths`, so a folder comes directly before everything in it, and the pages can be
//! searched like a book.

use hangar_backup_protocol::{compare_paths, is_below, Entry, EntryKind};

use super::{Store, StoreError};

/// What lies directly in a folder, as far as one answer goes.
#[derive(Debug, PartialEq, Eq)]
pub struct Folder {
    pub entries: Vec<Entry>,
    /// The last entry when there is more behind it.
    pub next: Option<String>,
}

struct Reader<'a> {
    store: &'a Store,
    snapshot: i64,
    pages: u32,
    /// The page read last.
    open: Option<(u32, Vec<Entry>)>,
}

impl Reader<'_> {
    async fn page(&mut self, page: u32) -> Result<&[Entry], StoreError> {
        if self.open.as_ref().is_none_or(|(open, _)| *open != page) {
            // Let go of first: a page can be large.
            self.open = None;
            let entries = self.store.page(self.snapshot, page).await?;
            let entries = entries.ok_or(StoreError::PagesMissing(self.snapshot))?;
            self.open = Some((page, entries));
        }
        Ok(self.open.as_ref().map_or(&[], |(_, entries)| entries))
    }

    async fn ends(
        &mut self,
        page: u32,
        before: &impl Fn(&str) -> bool,
    ) -> Result<bool, StoreError> {
        Ok(self
            .page(page)
            .await?
            .last()
            .is_none_or(|entry| before(&entry.path)))
    }

    /// The first entry from page `from` on that is not `before`, with its page. `before` must be
    /// true up to some place in the list and false from there on.
    async fn seek(
        &mut self,
        from: u32,
        before: impl Fn(&str) -> bool,
    ) -> Result<Option<(u32, Entry)>, StoreError> {
        // Larger and larger steps first: what is looked for is usually near.
        let (mut low, mut step) = (from, 1);
        let mut high = loop {
            if low >= self.pages {
                return Ok(None);
            }
            let probe = low.saturating_add(step - 1).min(self.pages - 1);
            if !self.ends(probe, &before).await? {
                break probe;
            }
            low = probe + 1;
            step = step.saturating_mul(2);
        };
        while low < high {
            let middle = low + (high - low) / 2;
            match self.ends(middle, &before).await? {
                true => low = middle + 1,
                false => high = middle,
            }
        }
        let entries = self.page(low).await?;
        let index = entries.partition_point(|entry| before(&entry.path));
        Ok(entries.get(index).map(|entry| (low, entry.clone())))
    }

    async fn find(&mut self, path: &str) -> Result<(u32, Entry), StoreError> {
        self.seek(0, |other| compare_paths(other, path).is_lt())
            .await?
            .filter(|(_, entry)| entry.path == path)
            .ok_or(StoreError::NotListed)
    }
}

/// Whether `other` comes before whatever follows `path` and everything in it.
fn up_to(path: &str) -> impl Fn(&str) -> bool + '_ {
    move |other| compare_paths(other, path).is_le() || is_below(other, path)
}

impl Store {
    async fn reader(&self, snapshot: i64) -> Result<Reader<'_>, StoreError> {
        Ok(Reader {
            store: self,
            snapshot,
            pages: self.db.pages(snapshot).await?,
            open: None,
        })
    }

    /// A file, folder or link of a snapshot.
    pub async fn entry(&self, snapshot: i64, path: &str) -> Result<Entry, StoreError> {
        let mut reader = self.reader(snapshot).await?;
        Ok(reader.find(path).await?.1)
    }

    /// What lies directly in `path`, or what the snapshot starts with, from behind `after` on.
    pub async fn folder(
        &self,
        snapshot: i64,
        path: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Folder, StoreError> {
        let mut reader = self.reader(snapshot).await?;
        let mut start = 0;
        if let Some(path) = path {
            let (page, folder) = reader.find(path).await?;
            if folder.kind != EntryKind::Directory {
                return Err(StoreError::NotListed);
            }
            start = page;
        }
        let mut found = match (after, path) {
            (Some(after), _) => reader.seek(start, up_to(after)).await?,
            (None, Some(path)) => {
                let before = |other: &str| compare_paths(other, path).is_le();
                reader.seek(start, before).await?
            }
            (None, None) => reader.seek(start, |_| false).await?,
        };
        let mut folder = Folder {
            entries: Vec::new(),
            next: None,
        };
        while let Some((page, entry)) = found {
            if path.is_some_and(|path| !is_below(&entry.path, path)) {
                break;
            }
            if folder.entries.len() >= limit {
                folder.next = folder.entries.last().map(|last| last.path.clone());
                break;
            }
            found = reader.seek(page, up_to(&entry.path)).await?;
            folder.entries.push(entry);
        }
        Ok(folder)
    }
}
