//! Whether what lies on a device right now is in its newest backups, for whoever wants to delete it.
//! The device names it page by page in the order of the file lists, so each list is read along with
//! it, a page at a time. Everything in doubt counts as not backed up.

use std::cmp::Ordering;
use std::collections::HashSet;

use hangar_backup_protocol::agent::{CoverEntry, CoverFound};
use hangar_backup_protocol::measure::{
    CoverAnswer, CoveringSnapshot, Uncovered, UncoveredWhy, MAX_UNCOVERED,
};
use hangar_backup_protocol::{
    compare_paths, is_below, reason, validate_path, Entry, EntryKind, MAX_WARNINGS,
};

use super::compare::List;
use super::{Store, StoreError};

/// The newest backup of one job that can be read.
struct Backup<'a> {
    list: List<'a>,
    snapshot: CoveringSnapshot,
    /// Files whose content the backup only has as it was while somebody wrote to them.
    changed: HashSet<String>,
    /// There were more warnings than are kept, so any file that no run would take over unread may
    /// be one of those.
    truncated: bool,
    used: bool,
    /// Its list could not be read on: it proves nothing any more.
    broken: bool,
}

impl Backup<'_> {
    /// What the list has at `path`. Paths are asked for in the order of `compare_paths`.
    async fn at(&mut self, path: &str) -> Result<Option<Entry>, StoreError> {
        loop {
            self.list.fill().await?;
            let Some(entry) = self.list.first() else {
                return Ok(None);
            };
            match compare_paths(&entry.path, path) {
                Ordering::Less => drop(self.list.next().await?),
                Ordering::Equal => return Ok(Some(entry.clone())),
                Ordering::Greater => return Ok(None),
            }
        }
    }

    /// Whether the backup has the file or link just as it is there now.
    fn has(&self, entry: &Entry, found: &CoverFound) -> bool {
        if self.changed.contains(&entry.path) || (self.truncated && entry.changed_ns.is_none()) {
            return false;
        }
        match (&entry.kind, found) {
            (EntryKind::File { size: was, .. }, CoverFound::File { size, modified_ns }) => {
                was == size && entry.modified_ns == *modified_ns
            }
            (EntryKind::Symlink { target: was, .. }, CoverFound::Symlink { target }) => {
                was == target
            }
            _ => false,
        }
    }
}

/// One check, fed with what the device finds in `folder`.
pub struct Cover<'a> {
    folder: String,
    backups: Vec<Backup<'a>>,
    answer: CoverAnswer,
    /// The last file or link taken in.
    last: Option<String>,
}

#[derive(sqlx::FromRow)]
struct Newest {
    id: i64,
    job_id: i64,
    job_name: String,
    started_ms: i64,
    kept: bool,
}

impl Store {
    /// Compares with the newest undamaged backup of each job of files of the device.
    pub async fn cover(&self, device: i64, folder: String) -> Result<Cover<'_>, StoreError> {
        let newest: Vec<Newest> = sqlx::query_as(
            "SELECT runs.id, job_id, json_extract(settings, '$.name') AS job_name, started_ms,
                    kept IS NOT NULL AS kept
             FROM runs JOIN jobs ON jobs.id = job_id
             WHERE runs.id IN
                 (SELECT MAX(id) FROM runs
                  WHERE device_id = ? AND has_snapshot = 1
                    AND id NOT IN (SELECT run_id FROM damaged_snapshots)
                  GROUP BY job_id)
               AND json_type(settings, '$.image') IS NULL
             ORDER BY kept DESC, runs.id DESC",
        )
        .bind(device)
        .fetch_all(&self.db.pool)
        .await?;
        let mut partial = false;
        let mut backups = Vec::new();
        for newest in newest {
            match self.backup_to_cover(&newest, &folder).await {
                Ok(backup) => backups.push(backup),
                Err(error) => {
                    eprintln!("error: reading backup {} for a check: {error}", newest.id);
                    partial = true;
                }
            }
        }
        Ok(Cover {
            folder,
            backups,
            answer: CoverAnswer {
                files: 0,
                bytes: 0,
                covered: 0,
                unreadable: 0,
                partial,
                uncovered: Vec::new(),
                snapshots: Vec::new(),
            },
            last: None,
        })
    }

    async fn backup_to_cover(
        &self,
        newest: &Newest,
        folder: &str,
    ) -> Result<Backup<'_>, StoreError> {
        let warnings = self.report(newest.id).await?.warnings;
        let mut connection = self.db.pool.acquire().await?;
        let mut list = List::open(self, &mut connection, newest.id).await?;
        drop(connection);
        list.seek(&|path: &str| compare_paths(path, folder).is_lt())
            .await?;
        let truncated = warnings.len() >= MAX_WARNINGS;
        let changed = warnings
            .into_iter()
            .filter(|warning| {
                let reason = warning.reason.as_ref();
                // A warning without a reason may be about anything, also a change.
                reason.is_none_or(|reason| reason.code == reason::FILE_CHANGED)
            })
            .map(|warning| warning.path)
            .collect();
        Ok(Backup {
            list,
            snapshot: CoveringSnapshot {
                snapshot_id: newest.id,
                job_id: newest.job_id,
                job_name: newest.job_name.clone(),
                backed_up_at: newest.started_ms / 1000,
                kept: newest.kept,
                damaged: false,
            },
            changed,
            truncated,
            used: false,
            broken: false,
        })
    }
}

impl Cover<'_> {
    /// Takes in a page of what the device found. What it says is not to be trusted: anything that
    /// is not in the folder or out of order makes the answer a partial one.
    pub async fn take(&mut self, entries: Vec<CoverEntry>) {
        for entry in entries {
            let inside = entry.path == self.folder || is_below(&entry.path, &self.folder);
            if !inside || validate_path(&entry.path).is_err() {
                self.answer.partial = true;
                continue;
            }
            let size = match entry.found {
                CoverFound::Unreadable => {
                    self.name(entry.path, 0, UncoveredWhy::Unreadable);
                    continue;
                }
                CoverFound::File { size, .. } => size,
                CoverFound::Symlink { .. } => 0,
            };
            let in_order = self
                .last
                .as_ref()
                .is_none_or(|last| compare_paths(last, &entry.path).is_lt());
            if !in_order {
                self.answer.partial = true;
                continue;
            }
            self.last = Some(entry.path.clone());
            self.answer.files += 1;
            self.answer.bytes = self.answer.bytes.saturating_add(size);
            match self.find(&entry).await {
                None => self.answer.covered += 1,
                Some(why) => self.name(entry.path, size, why),
            }
        }
    }

    /// `None` when a backup has it as it is.
    async fn find(&mut self, entry: &CoverEntry) -> Option<UncoveredWhy> {
        let mut why = UncoveredWhy::Missing;
        for backup in self.backups.iter_mut().filter(|backup| !backup.broken) {
            match backup.at(&entry.path).await {
                Ok(Some(listed)) if backup.has(&listed, &entry.found) => {
                    backup.used = true;
                    return None;
                }
                Ok(Some(_)) => why = UncoveredWhy::Changed,
                Ok(None) => {}
                Err(error) => {
                    let id = backup.snapshot.snapshot_id;
                    eprintln!("error: reading backup {id} for a check: {error}");
                    backup.broken = true;
                    self.answer.partial = true;
                }
            }
        }
        Some(why)
    }

    fn name(&mut self, path: String, size: u64, why: UncoveredWhy) {
        if self.answer.uncovered.len() < MAX_UNCOVERED {
            self.answer.uncovered.push(Uncovered { path, size, why });
        }
    }

    /// `unreadable` and `partial` are the device's word on how far it got.
    pub fn answer(mut self, unreadable: u64, partial: bool) -> CoverAnswer {
        self.answer.unreadable = unreadable.min(1 << 53);
        self.answer.partial |= partial;
        let used = self.backups.into_iter().filter(|backup| backup.used);
        self.answer.snapshots = used.map(|backup| backup.snapshot).collect();
        self.answer
            .snapshots
            .sort_by_key(|snapshot| std::cmp::Reverse(snapshot.snapshot_id));
        self.answer
    }
}
