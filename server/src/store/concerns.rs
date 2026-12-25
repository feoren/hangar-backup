//! Silent gaps: a folder that suddenly holds nothing, and a job that finds nothing new for weeks. Every
//! backup of such a job succeeds, so nothing else would say a word. A concern holds nothing back.
//!
//! It is found while a new backup is compared with the one before it, see [`super::compare`].

use hangar_backup_protocol::agent::Platform;
use hangar_backup_protocol::watch::{Concern, ConcernKind};
use hangar_backup_protocol::{rest_below, Entry};
use sqlx::SqliteConnection;

use super::compare::{is_file, Difference, List};
use super::{Store, StoreError};
use crate::clock::now_ms;
use crate::names::{name, parse};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Fewer files may well come and go.
const EMPTIED_FILES: u64 = 10;
/// Nothing new in so many backups in a row, over that long a time.
const STILL_RUNS: usize = 10;
const STILL_MS: i64 = 21 * DAY_MS;
/// What was usual is told by the backups of this long before, when there are enough of them.
const USUAL_MS: i64 = 60 * DAY_MS;
const USUAL_RUNS: usize = 5;
/// A longer time between two backups counts as this one: during a pause nobody looked.
const LONGEST_GAP_MS: i64 = 3 * DAY_MS;
/// So many backups are looked at: one an hour for longer than both times together.
const MAX_LOOKED_AT: i64 = 3000;

/// In a query on `concerns JOIN jobs`: whether it is still about the job as it is set now.
macro_rules! still_stands {
    () => {
        "(CASE kind WHEN 'folder_empty'
            THEN path IN (SELECT value FROM json_each(settings, '$.paths'))
            ELSE at_ms > chosen_ms END)"
    };
}
pub(crate) use still_stands;

/// The paths of a job, and what the differences between two backups say about each.
#[derive(Clone)]
pub(super) struct Watched {
    platform: Platform,
    paths: Vec<Folder>,
    /// Whether any file is new or changed.
    fresh: bool,
}

#[derive(Clone)]
struct Folder {
    path: String,
    /// Files that are gone.
    gone: u64,
    /// Whether a file is there that is new or changed.
    came: bool,
}

/// What a backup says about its job, for [`note`].
#[derive(Default)]
pub(super) struct Findings {
    /// `None` when there was nothing to compare with.
    brought: Option<bool>,
    emptied: Vec<String>,
    refilled: Vec<String>,
}

impl Watched {
    pub(super) fn new(platform: Platform, paths: Vec<String>) -> Self {
        let folder = |path| Folder {
            path,
            gone: 0,
            came: false,
        };
        Self {
            platform,
            paths: paths.into_iter().map(folder).collect(),
            fresh: false,
        }
    }

    pub(super) fn tell(&mut self, difference: &Difference<'_>) {
        let (before, after) = match *difference {
            Difference::Added(entry) => (None, Some(entry)),
            Difference::Changed { before, after } => (Some(before), Some(after)),
            Difference::Removed(entry) => (Some(entry), None),
        };
        let had = before.is_some_and(is_file);
        let has = after.is_some_and(is_file);
        self.fresh |= has;
        let Some(entry) = after.or(before).filter(|_| had || has) else {
            return;
        };
        for folder in &mut self.paths {
            if lies_in(entry, &folder.path, self.platform) {
                folder.came |= has;
                folder.gone += u64::from(had && !has);
            }
        }
    }
}

fn lies_in(entry: &Entry, folder: &str, platform: Platform) -> bool {
    rest_below(&entry.path, folder, platform).is_some()
}

impl Store {
    /// What the comparison of `run` with the backup before it says. After the admin chose other paths
    /// no folder counts as emptied.
    pub(super) async fn findings(
        &self,
        run: i64,
        watched: Watched,
        chosen_anew: bool,
    ) -> Result<Findings, StoreError> {
        let mut findings = Findings {
            brought: Some(watched.fresh),
            ..Findings::default()
        };
        let mut lost = Vec::new();
        for folder in watched.paths {
            if folder.came {
                findings.refilled.push(folder.path);
            } else if folder.gone >= EMPTIED_FILES && !chosen_anew {
                lost.push(folder.path);
            }
        }
        if !lost.is_empty() {
            findings.emptied = self.without_files(run, lost, watched.platform).await?;
        }
        Ok(findings)
    }

    /// Those of the folders in which a backup has no file. A path that is not there at all is left out
    /// when the backup says so itself: that is a gap, and known as one.
    async fn without_files(
        &self,
        run: i64,
        mut folders: Vec<String>,
        platform: Platform,
    ) -> Result<Vec<String>, StoreError> {
        let mut tx = self.db.pool.begin().await?;
        let lacks_path: bool = sqlx::query_scalar("SELECT lacks_path FROM runs WHERE id = ?")
            .bind(run)
            .fetch_one(&mut *tx)
            .await?;
        let mut list = List::open(self, &mut tx, run).await?;
        drop(tx);
        let mut listed = vec![];
        // Read through once: other spellings of a path on Windows may be anywhere.
        while let Some(entry) = list.next().await? {
            if is_file(&entry) {
                folders.retain(|folder| !lies_in(&entry, folder, platform));
                if folders.is_empty() {
                    break;
                }
            } else {
                let is_it = |path: &&String| rest_below(&entry.path, path, platform) == Some("");
                listed.extend(folders.iter().find(is_it).cloned());
            }
        }
        folders.retain(|folder| !lacks_path || listed.contains(folder));
        Ok(folders)
    }

    /// The open concerns, newest first.
    pub async fn concerns(&self) -> Result<Vec<Concern>, StoreError> {
        let rows: Vec<(i64, i64, i64, String, String)> = sqlx::query_as(concat!(
            "SELECT concerns.id, job_id, at_ms, kind, path
             FROM concerns JOIN jobs ON jobs.id = job_id
             WHERE dismissed_ms IS NULL AND ",
            still_stands!(),
            " ORDER BY concerns.id DESC"
        ))
        .fetch_all(&self.db.pool)
        .await?;
        let concern = |(id, job_id, at_ms, kind, path): (i64, i64, i64, String, String)| {
            Ok(Concern {
                id,
                job_id,
                at: at_ms / 1000,
                what: parse(&kind)?,
                path: Some(path).filter(|path| !path.is_empty()),
            })
        };
        rows.into_iter().map(concern).collect()
    }

    /// The admin knows. The name of its job, `None` when it was dismissed before.
    pub async fn dismiss_concern(&self, id: i64) -> Result<Option<String>, StoreError> {
        let job = sqlx::query_scalar(
            "UPDATE concerns SET dismissed_ms = ? WHERE id = ? AND dismissed_ms IS NULL
             RETURNING (SELECT json_extract(settings, '$.name') FROM jobs WHERE jobs.id = job_id)",
        )
        .bind(now_ms())
        .bind(id)
        .fetch_optional(&self.db.pool)
        .await?;
        let is_known: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM concerns WHERE id = ?)")
                .bind(id)
                .fetch_one(&self.db.pool)
                .await?;
        match is_known {
            true => Ok(job),
            false => Err(StoreError::NoConcern(id)),
        }
    }
}

/// Writes down what a backup says, raises what is new and takes away what is over.
pub(super) async fn note(
    tx: &mut SqliteConnection,
    run: i64,
    findings: &Findings,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE runs SET brought = ? WHERE id = ?")
        .bind(findings.brought)
        .bind(run)
        .execute(&mut *tx)
        .await?;
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT jobs.id, started_ms, chosen_ms FROM runs JOIN jobs ON jobs.id = job_id
         WHERE runs.id = ?1
           -- One that waited while a later one was compared says nothing about now.
           AND NOT EXISTS (SELECT 1 FROM runs AS later WHERE later.job_id = jobs.id
                           AND later.id > ?1 AND later.has_snapshot = 1 AND later.to_compare = 0)",
    )
    .bind(run)
    .fetch_optional(&mut *tx)
    .await?;
    let (Some((job, at_ms, chosen_ms)), Some(brought)) = (row, findings.brought) else {
        return Ok(());
    };
    sqlx::query(concat!(
        "DELETE FROM concerns WHERE job_id = ? AND NOT
           (SELECT ",
        still_stands!(),
        " FROM jobs WHERE jobs.id = job_id)"
    ))
    .bind(job)
    .execute(&mut *tx)
    .await?;
    for path in &findings.refilled {
        end(tx, job, ConcernKind::FolderEmpty, path).await?;
    }
    for path in &findings.emptied {
        // It had files in the meantime, so this is another time than one that was dismissed.
        raise(tx, job, ConcernKind::FolderEmpty, path, at_ms).await?;
    }
    if brought {
        return end(tx, job, ConcernKind::NothingNew, "").await;
    }
    let is_known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM concerns WHERE job_id = ? AND kind = ?)")
            .bind(job)
            .bind(name(ConcernKind::NothingNew)?)
            .fetch_one(&mut *tx)
            .await?;
    if is_known {
        return Ok(());
    }
    let looked_at: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT started_ms, brought FROM runs
         WHERE job_id = ? AND id <= ? AND brought IS NOT NULL AND started_ms > ?
         ORDER BY id DESC LIMIT ?",
    )
    .bind(job)
    .bind(run)
    .bind(chosen_ms)
    .bind(MAX_LOOKED_AT)
    .fetch_all(&mut *tx)
    .await?;
    if let Some(since_ms) = still_since(&looked_at) {
        raise(tx, job, ConcernKind::NothingNew, "", since_ms).await?;
    }
    Ok(())
}

async fn end(
    tx: &mut SqliteConnection,
    job: i64,
    kind: ConcernKind,
    path: &str,
) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM concerns WHERE job_id = ? AND kind = ? AND path = ?")
        .bind(job)
        .bind(name(kind)?)
        .bind(path)
        .execute(tx)
        .await?;
    Ok(())
}

async fn raise(
    tx: &mut SqliteConnection,
    job: i64,
    kind: ConcernKind,
    path: &str,
    at_ms: i64,
) -> Result<(), StoreError> {
    // Anew, with an id of its own.
    end(tx, job, kind, path).await?;
    sqlx::query("INSERT INTO concerns (job_id, kind, path, at_ms) VALUES (?, ?, ?, ?)")
        .bind(job)
        .bind(name(kind)?)
        .bind(path)
        .bind(at_ms)
        .execute(tx)
        .await?;
    Ok(())
}

/// Since when a job that used to find something finds nothing any more: the start of the first backup
/// without anything new. The backups with their start, newest first, and whether each brought something.
fn still_since(backups: &[(i64, bool)]) -> Option<i64> {
    let streak = backups.iter().take_while(|(_, brought)| !brought).count();
    let (still, before) = backups.split_at(streak);
    let (first_ms, _) = *still.last().filter(|_| streak >= STILL_RUNS)?;
    let gaps = still.windows(2).map(|pair| pair[0].0 - pair[1].0);
    let lasted: i64 = gaps.map(|gap| gap.clamp(0, LONGEST_GAP_MS)).sum();
    let usual: Vec<bool> = before
        .iter()
        .take_while(|(at_ms, _)| *at_ms >= first_ms - USUAL_MS)
        .map(|(_, brought)| *brought)
        .collect();
    let with_something = usual.iter().filter(|brought| **brought).count();
    let is_still =
        lasted >= STILL_MS && usual.len() >= USUAL_RUNS && with_something * 2 >= usual.len();
    is_still.then_some(first_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_still(backups: &[(i64, bool)]) -> bool {
        still_since(backups).is_some()
    }

    #[test]
    fn it_began_with_the_first_backup_without_anything_new() {
        // The backups of the days 39 to 60 brought nothing.
        let since = still_since(&backups(&daily(60, 1), 22));
        assert_eq!(since, Some(39 * DAY_MS));
        // Later backups do not move it.
        let since = still_since(&backups(&daily(65, 1), 27));
        assert_eq!(since, Some(39 * DAY_MS));
    }

    /// Backups at these days, newest first, of which the first `still` brought nothing.
    fn backups(days: &[i64], still: usize) -> Vec<(i64, bool)> {
        let at = |(index, day): (usize, &i64)| (day * DAY_MS, index >= still);
        days.iter().enumerate().map(at).collect()
    }

    fn daily(last: i64, first: i64) -> Vec<i64> {
        (first..=last).rev().collect()
    }

    #[test]
    fn a_job_that_used_to_find_something_is_missed_after_three_weeks() {
        assert!(is_still(&backups(&daily(60, 1), 22)));
        assert!(!is_still(&backups(&daily(60, 1), 21)), "20 days");
        assert!(!is_still(&backups(&daily(60, 1), 0)));
        // Once a week: ten backups are nine weeks.
        let weekly: Vec<i64> = (0..20).rev().map(|week| week * 7).collect();
        assert!(is_still(&backups(&weekly, 10)));
        assert!(!is_still(&backups(&weekly, 9)), "too few");
        assert!(!is_still(&[]));
    }

    #[test]
    fn a_job_that_rarely_changes_is_none() {
        let mut quiet = backups(&daily(100, 1), 100);
        assert!(!is_still(&quiet), "never anything");
        for at in (22..100).step_by(3) {
            quiet[at].1 = true;
        }
        assert!(!is_still(&quiet), "a third of the time");
        for at in (22..100).step_by(2) {
            quiet[at].1 = true;
        }
        assert!(is_still(&quiet));
        assert!(!is_still(&backups(&daily(25, 0), 22)), "nobody knows yet");
        // What was usual long ago does not count.
        let mut old = backups(&daily(200, 1), 100);
        old[100..161]
            .iter_mut()
            .for_each(|(_, brought)| *brought = false);
        old[22].1 = true;
        assert!(!is_still(&old));
    }

    #[test]
    fn a_pause_is_no_time_without_anything_new() {
        // Ten backups, and three weeks without any between them.
        let days = [daily(70, 66), daily(45, 1)].concat();
        assert!(!is_still(&backups(&days, 10)));
        assert!(is_still(&backups(&days, 24)));
    }

    #[test]
    fn a_clock_that_was_set_back_proves_nothing() {
        let days: Vec<i64> = (0..30).chain(daily(60, 1)).collect();
        assert!(!is_still(&backups(&days, 30)));
    }
}
