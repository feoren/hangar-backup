//! A few files of a backup by chance, for a trial of a restore (ADR 0007).

use hangar_backup_protocol::ease::{
    MAX_TRIAL_BYTES, MAX_TRIAL_FILE_BYTES, MAX_TRIAL_NAMES, MAX_TRIAL_PATH_BYTES,
};
use hangar_backup_protocol::{Entry, EntryKind};

use super::runs::object_name;
use super::{ObjectError, Store, StoreError};

/// Once there is something to try, no more pages than this are read for the rest.
const MAX_LISTS_READ: usize = 20;
/// Of a list that seems to have nothing to try, for example only empty files, no more than this.
const MAX_LISTS_SEARCHED: usize = 200;

impl Store {
    /// The paths of at most `max_files` files that have at most `max_bytes` together and
    /// [`MAX_TRIAL_BYTES`] each, or of the smallest one seen when each is larger. Nothing for a
    /// backup without a file. The files of one page lie beside each other, so they come from several
    /// pages; only one is in memory.
    ///
    /// Files that lie too deep for the agent, have too long a path or more than
    /// [`MAX_TRIAL_FILE_BYTES`] are passed over.
    ///
    /// `NothingToTry` when there are or may be files with content, but none that can be tried was
    /// seen: an empty one would pass every trial and say nothing about the rest.
    pub async fn sample(
        &self,
        snapshot: i64,
        max_files: usize,
        max_bytes: u64,
    ) -> Result<Vec<String>, StoreError> {
        let _turn = self
            .searches
            .acquire()
            .await
            .map_err(|_| StoreError::Stopping)?;
        let expected = self.db.pages(snapshot).await?;
        let there: u32 = sqlx::query_scalar("SELECT COUNT(*) FROM run_pages WHERE run_id = ?")
            .bind(snapshot)
            .fetch_one(&self.db.pool)
            .await?;
        if there != expected {
            return Err(StoreError::PagesMissing(snapshot));
        }
        let pages: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT object FROM run_pages WHERE run_id = ? AND (files IS NULL OR files > 0)
             ORDER BY page",
        )
        .bind(snapshot)
        .fetch_all(&self.db.pool)
        .await?;
        let mut dice = Dice::new()?;
        let mut all_seen = pages.len() <= MAX_LISTS_SEARCHED;
        let share = max_files.div_ceil(pages.len().max(1));
        let mut chosen: Vec<String> = Vec::new();
        let mut left = max_bytes;
        // One without content proves little, so it is only the last resort.
        let mut smallest: Option<(bool, u64, String)> = None;
        for (looked_at, page) in dice.shuffled(pages).take(MAX_LISTS_SEARCHED).enumerate() {
            if chosen.len() >= max_files || (!chosen.is_empty() && looked_at >= MAX_LISTS_READ) {
                break;
            }
            let entries = self.read_page(snapshot, object_name(page)?).await?;
            let files: Vec<(u64, &Entry)> = entries
                .iter()
                .filter_map(|entry| match entry.kind {
                    EntryKind::File { size, .. }
                        if size > MAX_TRIAL_FILE_BYTES || !can_be_placed(&entry.path) =>
                    {
                        all_seen &= size == 0;
                        None
                    }
                    EntryKind::File { size, .. } => Some((size, entry)),
                    EntryKind::Directory | EntryKind::Symlink { .. } => None,
                })
                .collect();
            let least = files.iter().min_by_key(|(size, _)| (*size == 0, *size));
            if let Some((size, entry)) = least {
                let rank = (*size == 0, *size);
                if smallest
                    .as_ref()
                    .is_none_or(|(empty, size, _)| rank < (*empty, *size))
                {
                    smallest = Some((rank.0, rank.1, entry.path.clone()));
                }
            }
            let mut wanted = share.min(max_files - chosen.len());
            for (size, entry) in dice.shuffled(files) {
                if wanted == 0 {
                    break;
                }
                if (1..=left.min(MAX_TRIAL_BYTES)).contains(&size) {
                    left -= size;
                    wanted -= 1;
                    chosen.push(entry.path.clone());
                }
            }
        }
        if chosen.is_empty() {
            if !all_seen && smallest.as_ref().is_none_or(|(empty, _, _)| *empty) {
                return Err(StoreError::NothingToTry);
            }
            chosen.extend(smallest.map(|(_, _, path)| path));
        }
        Ok(chosen)
    }
}

/// Whether the agent can put a file of this path into the folder of a trial.
fn can_be_placed(path: &str) -> bool {
    let names = path.split('/').filter(|name| !name.is_empty());
    path.len() <= MAX_TRIAL_PATH_BYTES && names.count() <= MAX_TRIAL_NAMES
}

/// SplitMix64 from a random start: this only has to spread, nobody gains by guessing it.
struct Dice(u64);

impl Dice {
    fn new() -> Result<Self, StoreError> {
        let mut seed = [0; 8];
        getrandom::fill(&mut seed).map_err(|_| ObjectError::Random)?;
        Ok(Self(u64::from_le_bytes(seed)))
    }

    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ (value >> 31)) % (end.max(1) as u64)) as usize
    }

    fn shuffled<T>(&mut self, mut items: Vec<T>) -> std::vec::IntoIter<T> {
        for last in (1..items.len()).rev() {
            let other = self.below(last + 1);
            items.swap(last, other);
        }
        items.into_iter()
    }
}
