//! Cuts the file list into pages the server accepts: by entries, by chunk references and by the
//! size of their JSON.

use hangar_backup_protocol::agent::{MAX_PAGE_CHUNKS, MAX_PAGE_ENTRIES, TARGET_PAGE_BYTES};
use hangar_backup_protocol::{Entry, EntryKind};

/// JSON bytes of a chunk reference (`{"id":"<64>","len":4194304},`) and of an entry besides its
/// path, rounded up.
const CHUNK_JSON_BYTES: usize = 100;
const ENTRY_JSON_BYTES: usize = 200;

#[derive(Default)]
pub struct PageBuilder {
    entries: Vec<Entry>,
    chunks: usize,
    bytes: usize,
}

impl PageBuilder {
    /// Adds an entry; returns the pages that are complete because of it, in order.
    pub fn push(&mut self, entry: Entry) -> Vec<Vec<Entry>> {
        let (chunks, bytes) = weight(&entry);
        let mut done = Vec::new();
        let full = self.entries.len() + 1 > MAX_PAGE_ENTRIES
            || self.chunks + chunks > MAX_PAGE_CHUNKS
            || self.bytes + bytes > TARGET_PAGE_BYTES;
        if full && !self.entries.is_empty() {
            done.extend(self.take());
        }
        self.entries.push(entry);
        self.chunks += chunks;
        self.bytes += bytes;
        // A file with more chunks than a page holds gets one of its own.
        if self.chunks > MAX_PAGE_CHUNKS || self.bytes > TARGET_PAGE_BYTES {
            done.extend(self.take());
        }
        done
    }

    pub fn finish(&mut self) -> Option<Vec<Entry>> {
        self.take()
    }

    fn take(&mut self) -> Option<Vec<Entry>> {
        self.chunks = 0;
        self.bytes = 0;
        (!self.entries.is_empty()).then(|| std::mem::take(&mut self.entries))
    }
}

fn weight(entry: &Entry) -> (usize, usize) {
    let (chunks, extra) = match &entry.kind {
        EntryKind::File { chunks, .. } => (chunks.len(), 0),
        EntryKind::Symlink { target, .. } => (0, target.len()),
        EntryKind::Directory => (0, 0),
    };
    (
        chunks,
        ENTRY_JSON_BYTES + entry.path.len() + extra + chunks * CHUNK_JSON_BYTES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_backup_protocol::{ChunkId, ChunkRef};

    fn file(path: &str, chunks: usize) -> Entry {
        let chunk = ChunkRef {
            id: ChunkId::of(b"x"),
            len: 1,
        };
        Entry {
            path: path.into(),
            kind: EntryKind::File {
                size: chunks as u64,
                chunks: vec![chunk; chunks],
            },
            modified_ns: 0,
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
        }
    }

    fn pages(entries: Vec<Entry>) -> Vec<usize> {
        let mut builder = PageBuilder::default();
        let mut sizes: Vec<usize> = entries
            .into_iter()
            .flat_map(|entry| builder.push(entry))
            .map(|page| page.len())
            .collect();
        sizes.extend(builder.finish().map(|page| page.len()));
        sizes
    }

    #[test]
    fn a_page_ends_at_the_entry_limit() {
        let entries = (0..MAX_PAGE_ENTRIES * 2 + 1).map(|i| file(&format!("/{i}"), 0));
        assert_eq!(
            pages(entries.collect()),
            [MAX_PAGE_ENTRIES, MAX_PAGE_ENTRIES, 1]
        );
    }

    #[test]
    fn a_page_ends_at_the_chunk_limit_and_a_huge_file_stands_alone() {
        let half = MAX_PAGE_CHUNKS / 2 + 1;
        let entries = vec![
            file("/a", half),
            file("/b", half),
            file("/huge", MAX_PAGE_CHUNKS + 1),
            file("/c", 1),
        ];
        assert_eq!(pages(entries), [1, 1, 1, 1]);
    }

    #[test]
    fn a_page_ends_at_the_byte_target() {
        let long = format!("/{}", "x".repeat(30_000));
        let entries = (0..300).map(|_| file(&long, 0)).collect::<Vec<_>>();
        let sizes = pages(entries);
        assert!(sizes.len() >= 2);
        assert_eq!(sizes.iter().sum::<usize>(), 300);
        assert!(sizes
            .iter()
            .all(|size| size * 30_000 <= TARGET_PAGE_BYTES + 30_000));
    }

    #[test]
    fn nothing_makes_no_page() {
        assert!(pages(Vec::new()).is_empty());
    }
}
