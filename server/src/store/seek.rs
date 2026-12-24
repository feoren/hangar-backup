//! The search over all backups of a device. Backups share the pages of their lists that did not
//! change, so each page is read once, with the newest backup that has it (ADR 0007).

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher as _;
use std::sync::{MutexGuard, PoisonError};

use hangar_backup_protocol::ease::{DeviceSearch, FoundFile};

use super::browse::name_holds;
use super::runs::object_name;
use super::{ObjectError, Store, StoreError};
use crate::person::Person;

/// What one answer does at most, so no request holds the server for long.
const MAX_LISTS_READ: usize = 50;
const MAX_LOOKED_AT: usize = 100;
const MAX_FOUND: usize = 200;
/// Searches whose paths are remembered, and how many of each. Behind that a path may be told again.
const MAX_SESSIONS: usize = 16;
const MAX_TOLD: usize = 100_000;

/// What each search has told. Only in memory, because it is about names;
/// after a restart a path may be told a second time, with an older backup.
#[derive(Default)]
pub(super) struct Sessions {
    /// The one used last is at the end.
    open: Vec<(SearchId, Told)>,
}

/// Who searches which device, and the number in the cursor: a cursor of somebody else or of another
/// device finds nothing here.
type SearchId = (Person, i64, u64);

#[derive(Default)]
struct Told {
    /// The answer a path was in, by the hash of the path.
    steps: HashMap<u64, u32>,
    hasher: RandomState,
}

impl Sessions {
    fn of(&mut self, id: SearchId) -> &mut Told {
        let told = match self.open.iter().position(|(other, _)| *other == id) {
            Some(place) => self.open.remove(place).1,
            None => Told::default(),
        };
        if self.open.len() >= MAX_SESSIONS {
            self.open.remove(0);
        }
        self.open.push((id, told));
        let last = self.open.len() - 1;
        &mut self.open[last].1
    }
}

impl Told {
    /// `false` when an answer before this one had the path.
    fn is_new(&mut self, path: &str, step: u32) -> bool {
        let hash = self.hasher.hash_one(path);
        if self.steps.contains_key(&hash) {
            return false;
        }
        if self.steps.len() < MAX_TOLD {
            self.steps.insert(hash, step);
        }
        true
    }
}

/// Where a search goes on. The web interface hands it back as it is; it names no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cursor {
    session: u64,
    /// How many answers came before.
    step: u32,
    /// The newest backup when the search began: later ones do not mix in.
    top: i64,
    snapshot: i64,
    page: u32,
    /// The entry of that page.
    index: usize,
}

impl Cursor {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let cursor = Self {
            session: parts.next()?.parse().ok()?,
            step: parts.next()?.parse().ok()?,
            top: parts.next()?.parse().ok()?,
            snapshot: parts.next()?.parse().ok()?,
            page: parts.next()?.parse().ok()?,
            index: parts.next()?.parse().ok()?,
        };
        parts.next().is_none().then_some(cursor)
    }

    fn text(self) -> String {
        format!(
            "{}.{}.{}.{}.{}.{}",
            self.session, self.step, self.top, self.snapshot, self.page, self.index
        )
    }
}

#[derive(sqlx::FromRow)]
struct Backup {
    id: i64,
    job_id: i64,
    started_ms: i64,
    /// Whether it is the newest one of its job.
    newest: bool,
}

impl Store {
    fn told(&self) -> MutexGuard<'_, Sessions> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Files, folders and links of all backups of a device whose name holds `text`, the newest
    /// backups first and each path once.
    pub async fn search_device(
        &self,
        who: Person,
        device: i64,
        text: &str,
        cursor: Option<&str>,
    ) -> Result<DeviceSearch, StoreError> {
        self.visible_device(who, device).await?;
        let _turn = self
            .searches
            .acquire()
            .await
            .map_err(|_| StoreError::Stopping)?;
        let begin = match cursor {
            Some(text) => Cursor::parse(text).ok_or(StoreError::Cursor)?,
            None => {
                let mut session = [0; 8];
                getrandom::fill(&mut session).map_err(|_| ObjectError::Random)?;
                Cursor {
                    session: u64::from_le_bytes(session),
                    step: 0,
                    top: i64::MAX,
                    snapshot: i64::MAX,
                    page: 0,
                    index: 0,
                }
            }
        };
        // Asked again, an answer is the same as before.
        let search = (who, device, begin.session);
        self.told()
            .of(search)
            .steps
            .retain(|_, step| *step < begin.step);
        let (backups, total): (Vec<Backup>, i64) = {
            let mut tx = self.db.pool.begin().await?;
            let backups = sqlx::query_as(
                "SELECT runs.id, job_id, started_ms,
                   NOT EXISTS (SELECT 1 FROM runs AS later WHERE later.job_id = runs.job_id
                     AND later.id > runs.id AND later.id <= ?2 AND later.has_snapshot = 1)
                     AS newest
                 FROM runs JOIN jobs ON jobs.id = job_id
                 WHERE runs.device_id = ?1 AND has_snapshot = 1 AND runs.id <= ?3
                   AND json_type(settings, '$.image') IS NULL
                 ORDER BY runs.id DESC LIMIT ?4",
            )
            .bind(device)
            .bind(begin.top)
            .bind(begin.snapshot.min(begin.top))
            .bind(i64::try_from(MAX_LOOKED_AT + 1).unwrap_or(i64::MAX))
            .fetch_all(&mut *tx)
            .await?;
            let total = sqlx::query_scalar(
                "SELECT COUNT(*) FROM runs JOIN jobs ON jobs.id = job_id
                 WHERE runs.device_id = ? AND has_snapshot = 1 AND runs.id <= ?
                   AND json_type(settings, '$.image') IS NULL",
            )
            .bind(device)
            .bind(begin.top)
            .fetch_one(&mut *tx)
            .await?;
            (backups, total)
        };
        let mut answer = DeviceSearch {
            found: Vec::new(),
            next: None,
            searched: 0,
            total: total.unsigned_abs(),
            incomplete: false,
        };
        let top = match begin.top {
            i64::MAX => backups.first().map_or(0, |newest| newest.id),
            top => top,
        };
        let next = |snapshot, page, index| {
            let next = Cursor {
                step: begin.step.saturating_add(1),
                top,
                snapshot,
                page,
                index,
                ..begin
            };
            Some(next.text())
        };
        let needle = text.to_lowercase();
        let mut read = 0;
        for (looked_at, backup) in backups.iter().enumerate() {
            if looked_at >= MAX_LOOKED_AT {
                answer.next = next(backup.id, 0, 0);
                break;
            }
            // The one it stopped at may have been deleted since: then the older ones begin afresh, and
            // what was told of it is not told again.
            let (first, skip) = match backup.id == begin.snapshot {
                true => (begin.page, begin.index),
                false => (0, 0),
            };
            let pages: Vec<(u32, Vec<u8>)> = sqlx::query_as(
                "SELECT page, object FROM run_pages WHERE run_id = ?1 AND page >= ?2
                   AND NOT EXISTS (
                     SELECT 1 FROM run_pages AS later CROSS JOIN runs ON runs.id = later.run_id
                     WHERE later.object = run_pages.object AND later.run_id > ?1
                       AND later.run_id <= ?3 AND device_id = ?4 AND has_snapshot = 1)
                 ORDER BY page",
            )
            .bind(backup.id)
            .bind(first)
            .bind(top)
            .bind(device)
            .fetch_all(&self.db.pool)
            .await?;
            for (page, object) in pages {
                if read >= MAX_LISTS_READ {
                    answer.next = next(backup.id, page, 0);
                    break;
                }
                read += 1;
                let entries = match self.read_page(backup.id, object_name(object)?).await {
                    Ok(entries) => entries,
                    // The others still say something.
                    Err(error) if error.is_damage() => {
                        answer.incomplete = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let from = if page == first { skip } else { 0 };
                let mut sessions = self.told();
                let told = sessions.of(search);
                for (index, entry) in entries.into_iter().enumerate().skip(from) {
                    if !name_holds(&entry.path, &needle) || !told.is_new(&entry.path, begin.step) {
                        continue;
                    }
                    answer.found.push(FoundFile {
                        kind: (&entry.kind).into(),
                        path: entry.path,
                        modified_ns: entry.modified_ns,
                        snapshot_id: backup.id,
                        job_id: backup.job_id,
                        backed_up_at: backup.started_ms / 1000,
                        in_newest: backup.newest,
                    });
                    if answer.found.len() >= MAX_FOUND {
                        answer.next = next(backup.id, page, index + 1);
                        break;
                    }
                }
                if answer.next.is_some() {
                    break;
                }
            }
            if answer.next.is_some() {
                break;
            }
        }
        // Those behind the one it goes on with.
        answer.searched = match answer.next.as_deref().and_then(Cursor::parse) {
            None => answer.total,
            Some(next) => sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM runs JOIN jobs ON jobs.id = job_id
                 WHERE runs.device_id = ? AND has_snapshot = 1 AND runs.id > ? AND runs.id <= ?
                   AND json_type(settings, '$.image') IS NULL",
            )
            .bind(device)
            .bind(next.snapshot)
            .bind(top)
            .fetch_one(&self.db.pool)
            .await?
            .unsigned_abs(),
        };
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_reads_back_and_nothing_else_is_one() {
        let cursor = Cursor {
            session: u64::MAX,
            step: 3,
            top: 9,
            snapshot: 7,
            page: 5,
            index: 1999,
        };
        assert_eq!(Cursor::parse(&cursor.text()), Some(cursor));
        for wrong in [
            "",
            "1",
            "1.2.3.4.5",
            "1.2.3.4.5.6.7",
            "a.2.3.4.5.6",
            "1.-2.3.4.5.6",
        ] {
            assert_eq!(Cursor::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn only_the_last_searches_are_remembered() {
        let mut sessions = Sessions::default();
        let search = |id| (Person::Admin, 1, id);
        assert!(sessions.of(search(1)).is_new("/a", 0));
        for id in 2..=MAX_SESSIONS as u64 {
            sessions.of(search(id));
        }
        assert!(
            !sessions.of(search(1)).is_new("/a", 1),
            "used again, so it stays"
        );
        sessions.of(search(99));
        assert_eq!(sessions.open.len(), MAX_SESSIONS);
        assert!(!sessions.of(search(1)).is_new("/a", 1));
        assert!(sessions.of(search(2)).is_new("/a", 1));
        assert!(sessions.of((Person::Member(1), 1, 1)).is_new("/a", 1));
    }
}
