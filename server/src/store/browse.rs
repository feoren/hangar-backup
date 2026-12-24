//! Looking into a snapshot without reading all of its file list. The list is sorted by
//! `compare_paths`, so a folder comes directly before everything in it, and the pages can be
//! searched like a book.

use hangar_backup_protocol::{compare_paths, is_below, Entry, EntryKind};

use super::{Store, StoreError};
use crate::person::Person;

/// What lies directly in a folder, as far as one answer goes.
#[derive(Debug, PartialEq, Eq)]
pub struct Folder {
    /// Without the chunks of the files.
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

/// What to look for in a snapshot's names.
#[derive(Debug, Clone, Copy)]
pub struct Search<'a> {
    /// Part of a name, in any case.
    pub text: &'a str,
    /// Only what lies below this folder.
    pub folder: Option<&'a str>,
    /// Go on behind this path, which an earlier answer named as `next`.
    pub after: Option<&'a str>,
    /// At most so many entries in the answer.
    pub limit: usize,
}

/// What a search found, as far as one answer goes.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    /// Without the chunks of the files.
    pub entries: Vec<Entry>,
    /// The last entry looked at when the search is not at its end.
    pub next: Option<String>,
}

/// Pages one answer reads at most, so no request holds the server for long: with the largest
/// pages this is about 100,000 entries, and the answer says where to go on.
pub const SEARCH_PAGES: u32 = 50;

/// Whether the name of `path`, its last part, holds `needle`; `needle` is in lower case.
pub(super) fn name_holds(path: &str, needle: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.is_ascii() && needle.is_ascii() {
        let (name, needle) = (name.as_bytes(), needle.as_bytes());
        return needle.is_empty()
            || name
                .windows(needle.len())
                .any(|part| part.eq_ignore_ascii_case(needle));
    }
    name.to_lowercase().contains(needle)
}

/// An entry without the chunks of its content. A file can name hundreds of thousands, and an answer
/// has many files.
fn without_chunks(entry: &Entry) -> Entry {
    Entry {
        path: entry.path.clone(),
        kind: match &entry.kind {
            EntryKind::File { size, .. } => EntryKind::File {
                size: *size,
                chunks: Vec::new(),
            },
            other => other.clone(),
        },
        ..*entry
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
    pub async fn entry(&self, who: Person, snapshot: i64, path: &str) -> Result<Entry, StoreError> {
        self.visible(who, snapshot).await?;
        let mut reader = self.reader(snapshot).await?;
        Ok(reader.find(path).await?.1)
    }

    /// What a path is in a snapshot, and the page that says so. A path that is not there and would
    /// begin its page could also stand at the end of the one before: then no page says it alone.
    pub(super) async fn page_of(
        &self,
        snapshot: i64,
        path: &str,
    ) -> Result<(Option<u32>, Option<Entry>), StoreError> {
        let mut reader = self.reader(snapshot).await?;
        let before = |other: &str| compare_paths(other, path).is_lt();
        let Some((page, entry)) = reader.seek(0, before).await? else {
            return Ok((None, None));
        };
        if entry.path == path {
            return Ok((Some(page), Some(entry)));
        }
        let begins = reader.page(page).await?.first().map(|first| &first.path) == Some(&entry.path);
        Ok(((!begins).then_some(page), None))
    }

    /// The entries of a snapshot, or of a folder in it, whose name holds a text, in the order of
    /// the file list. Reads page after page, at most [`SEARCH_PAGES`] of them.
    pub async fn search(
        &self,
        who: Person,
        snapshot: i64,
        search: Search<'_>,
    ) -> Result<Found, StoreError> {
        self.visible(who, snapshot).await?;
        let _turn = self
            .searches
            .acquire()
            .await
            .map_err(|_| StoreError::Stopping)?;
        let mut reader = self.reader(snapshot).await?;
        let needle = search.text.to_lowercase();
        let mut start = 0;
        if let Some(folder) = search.folder {
            let (page, entry) = reader.find(folder).await?;
            if entry.kind != EntryKind::Directory {
                return Err(StoreError::NotListed);
            }
            start = page;
        }
        // What is passed already: the folder itself, or what an earlier answer ended with.
        let passed = search.after.or(search.folder);
        let before =
            |other: &str| passed.is_some_and(|passed| compare_paths(other, passed).is_le());
        let mut found = Found {
            entries: Vec::new(),
            next: None,
        };
        let Some((mut page, _)) = reader.seek(start, before).await? else {
            return Ok(found);
        };
        let mut read = 0;
        loop {
            let entries = reader.page(page).await?;
            let from = entries.partition_point(|entry| before(&entry.path));
            for entry in &entries[from..] {
                if search
                    .folder
                    .is_some_and(|folder| !is_below(&entry.path, folder))
                {
                    return Ok(found);
                }
                if name_holds(&entry.path, &needle) {
                    found.entries.push(without_chunks(entry));
                    if found.entries.len() >= search.limit {
                        found.next = Some(entry.path.clone());
                        return Ok(found);
                    }
                }
            }
            let last = entries.last().map(|entry| entry.path.clone());
            page += 1;
            read += 1;
            if page >= reader.pages {
                return Ok(found);
            }
            if read >= SEARCH_PAGES {
                found.next = last;
                return Ok(found);
            }
        }
    }

    /// What lies directly in `path`, or what the snapshot starts with, from behind `after` on.
    pub async fn folder(
        &self,
        who: Person,
        snapshot: i64,
        path: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Folder, StoreError> {
        self.visible(who, snapshot).await?;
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
            folder.entries.push(without_chunks(&entry));
        }
        Ok(folder)
    }
}
