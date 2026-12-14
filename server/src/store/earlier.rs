//! What a run takes over unread: the files an earlier run of the job has listed.

use hangar_backup_protocol::{ChunkRef, Entry, EntryKind};

use super::{blocking, read_page, RunOf, Store, StoreError};

impl Store {
    /// The files on a page of the baseline of a running run, or of the run it goes on with, and
    /// the next page if there is one. Only those that may be taken over: the device's own chunks,
    /// and all of them there. It reads the others again, so one lost chunk costs one file and not
    /// the backup. For the same reason a damaged page has nothing to offer.
    pub async fn earlier_files(
        &self,
        of: RunOf,
        earlier: i64,
        page: u32,
    ) -> Result<(Vec<Entry>, Option<u32>), StoreError> {
        let turn = self.turn(of.device).await?;
        let (pages, object) = self.db.earlier_page(of, earlier, page).await?;
        let next = (page.saturating_add(1) < pages).then_some(page + 1);
        let Some(object) = object else {
            return Ok((Vec::new(), next));
        };
        let store = self.pages.clone();
        let (turn, read) = blocking(move || Ok((turn, read_page(&store, earlier, object)))).await?;
        let mut entries = match read {
            Ok(entries) => entries,
            // Whatever is wrong with the page, the files of it can still be read on the device.
            Err(error) => {
                eprintln!("error: run {} goes on without a page: {error}", of.run);
                return Ok((Vec::new(), next));
            }
        };
        entries.retain(|entry| entry.changed_ns.is_some() && chunks(entry).is_some());
        let refs: Vec<ChunkRef> = entries
            .iter()
            .filter_map(chunks)
            .flatten()
            .copied()
            .collect();
        let (names, sent) = self.sent(of.device, &refs).await?;
        let store = self.chunks.clone();
        blocking(move || {
            let _turn = turn;
            let mut there = Vec::with_capacity(names.len());
            for (name, sent) in names.iter().zip(sent) {
                there.push(sent && store.contains(name).unwrap_or(false));
            }
            let mut there = there.into_iter();
            entries.retain(|entry| {
                let count = chunks(entry).map_or(0, <[_]>::len);
                // All of them have to go by, also behind a missing one.
                there.by_ref().take(count).filter(|there| !there).count() == 0
            });
            Ok((entries, next))
        })
        .await
    }
}

fn chunks(entry: &Entry) -> Option<&[ChunkRef]> {
    match &entry.kind {
        EntryKind::File { chunks, .. } => Some(chunks),
        EntryKind::Directory | EntryKind::Symlink { .. } => None,
    }
}
