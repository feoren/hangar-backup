//! Which snapshots of a job may go, as its retention says.

use std::collections::{BTreeMap, HashSet};

use hangar_backup_protocol::Retention;
use sqlx::SqliteConnection;

use super::compare;
use super::runs::{forget_snapshot, object_name};
use super::{Store, StoreError};

/// Set while no snapshot goes by itself, see [`Store::retention_held`].
const HELD: &str = "retention_held";

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What `keep_last` keeps in any case, counted back from now. Runs are started by the device: one
/// that was taken over could otherwise start as many as it likes and so push out every good
/// snapshot within minutes.
const KEEP_LAST_FLOOR_MS: i64 = 14 * DAY_MS;

/// Pages without a count that are read in one round, so that a large old store does not hold up
/// the server.
const COUNT_AT_ONCE: i64 = 64;

/// What decides whether a snapshot stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    id: i64,
    full: bool,
    /// It ended without a warning.
    complete: bool,
    /// As the server counted them on its pages, never as the device said.
    files: i64,
    started_ms: i64,
    /// Somebody at the device started it, who may be any of its users.
    local: bool,
    /// The admin keeps it.
    kept: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    job_id: i64,
    keep_last: Option<u32>,
    keep_days: Option<u32>,
    id: i64,
    full: bool,
    complete: bool,
    files: i64,
    /// A page whose files the server has not counted yet.
    uncounted: bool,
    started_ms: i64,
    local: bool,
    marked: bool,
    /// Its file lists are compared, unlike those of an image.
    compared: bool,
    last_alarm: i64,
}

/// What the retention of a job looks at.
struct Job {
    retention: Retention,
    /// Newest first.
    snapshots: Vec<Snapshot>,
    compared: bool,
    last_alarm: i64,
}

impl Job {
    /// What the next backup may be compared with for the alarm. That is the older measure of now,
    /// and the oldest after it: without that one the measure would grow old for ever, as all after
    /// it are gone before they are old enough.
    fn measures(&self, now_ms: i64) -> Vec<i64> {
        if !self.compared {
            return Vec::new();
        }
        let one = |one: &Snapshot| (one.id, one.started_ms);
        let backups: Vec<_> = self.snapshots.iter().map(one).collect();
        match compare::base(&backups, self.last_alarm, now_ms) {
            Some(at) => (at.saturating_sub(1)..=at)
                .map(|at| backups[at].0)
                .collect(),
            None => Vec::new(),
        }
    }
}

impl Store {
    /// Forgets the snapshots that the retention of their job does not keep. One that is being
    /// restored goes later. Those of a job with an open alarm stay, and so do all until the newest
    /// is compared with the one before. What the next one is compared with for the alarm stays too.
    pub async fn retain(&self, now_ms: i64) -> Result<(), StoreError> {
        if self.retention_held().await? {
            return Ok(());
        }
        self.count_files().await?;
        let mut connection = self.db.pool.acquire().await?;
        let going = surplus(&mut connection, now_ms).await?;
        drop(connection);
        if going.is_empty() {
            return Ok(());
        }
        // The database may be an older copy that does not know which ones the admin keeps.
        for snapshot in going {
            self.adopt_mark(snapshot).await?;
        }
        // Looked at again where nobody can change a rule or delete one in between.
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        for snapshot in surplus(&mut tx, now_ms).await? {
            match forget_snapshot(&mut tx, snapshot).await {
                Ok(()) | Err(StoreError::Restoring(_) | StoreError::Kept(_)) => {}
                Err(error) => return Err(error),
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Whether the database was an older copy or made anew, so it may know rules that the admin has
    /// changed since. Until the admin has looked at them, nothing is deleted by such a rule.
    pub async fn retention_held(&self) -> Result<bool, StoreError> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM meta WHERE key = ?)")
                .bind(HELD)
                .fetch_one(&self.db.pool)
                .await?,
        )
    }

    /// Counts the files on pages that came without a count: from before the server counted them,
    /// or taken in from a manifest. Until all pages of a job are counted, its retention waits.
    ///
    /// Each round goes on after the page the last one ended with, and starts again from the first
    /// once it reaches the end: pages that cannot be read stay without a count, and however many of
    /// them there are, they must not keep the pages of other jobs from their turn.
    async fn count_files(&self) -> Result<(), StoreError> {
        let after = self.counted_up_to().clone();
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT run_id, object FROM run_pages JOIN runs ON runs.id = run_id
             WHERE files IS NULL AND has_snapshot = 1 AND object > ?
             GROUP BY object ORDER BY object LIMIT ?",
        )
        .bind(after.as_slice())
        .bind(COUNT_AT_ONCE)
        .fetch_all(&self.db.pool)
        .await?;
        // Set before the pages are read: one that fails is passed over next time.
        *self.counted_up_to() = match rows.last() {
            Some((_, last)) if i64::try_from(rows.len()) == Ok(COUNT_AT_ONCE) => last.clone(),
            _ => Vec::new(),
        };
        for (run, object) in rows {
            let name = object_name(object)?;
            let files = match self.read_listing(run, name).await {
                Ok(listing) => listing.count(),
                // The sweep names a damaged list; its job keeps everything meanwhile.
                Err(StoreError::FileList { .. }) => continue,
                Err(error) => return Err(error),
            };
            sqlx::query("UPDATE run_pages SET files = ? WHERE object = ? AND files IS NULL")
                .bind(files)
                .bind(name.as_bytes().as_slice())
                .execute(&self.db.pool)
                .await?;
        }
        Ok(())
    }

    fn counted_up_to(&self) -> std::sync::MutexGuard<'_, Vec<u8>> {
        self.counted_up_to
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub async fn resume_retention(&self) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM meta WHERE key = ?")
            .bind(HELD)
            .execute(&self.db.pool)
            .await?;
        Ok(())
    }
}

pub(super) async fn hold(connection: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO meta (key, value) VALUES (?, x'01') ON CONFLICT DO NOTHING")
        .bind(HELD)
        .execute(connection)
        .await?;
    Ok(())
}

/// The snapshots of all jobs that no rule keeps. Those of a job that is being backed up wait: the
/// run may build upon them.
async fn surplus(connection: &mut SqliteConnection, now_ms: i64) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT job_id, json_extract(settings, '$.retention.keep_last') AS keep_last,
                json_extract(settings, '$.retention.keep_days') AS keep_days,
                runs.id, kind = 'full' AS full, state = 'succeeded' AS complete,
                (SELECT COALESCE(SUM(files), 0) FROM run_pages WHERE run_id = runs.id) AS files,
                EXISTS (SELECT 1 FROM run_pages WHERE run_id = runs.id AND files IS NULL)
                  AS uncounted,
                started_ms, local, kept IS NOT NULL AS marked,
                json_type(settings, '$.image') IS NULL OR json_type(settings, '$.image') = 'null'
                  AS compared,
                (SELECT COALESCE(MAX(run_id), 0) FROM alarms JOIN runs AS own ON own.id = run_id
                 WHERE own.job_id = jobs.id) AS last_alarm
         FROM runs JOIN jobs ON jobs.id = job_id
         WHERE has_snapshot = 1
           AND COALESCE(json_extract(settings, '$.retention.keep_last'),
                        json_extract(settings, '$.retention.keep_days')) IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM runs AS own
                           WHERE own.job_id = jobs.id AND own.state = 'running')
           AND NOT EXISTS (SELECT 1 FROM runs AS own
                           WHERE own.job_id = jobs.id AND own.to_compare = 1)
           AND NOT EXISTS (SELECT 1 FROM alarms JOIN runs AS own ON own.id = run_id
                           WHERE own.job_id = jobs.id AND dismissed_ms IS NULL)
         ORDER BY runs.id DESC",
    )
    .fetch_all(connection)
    .await?;
    let mut jobs: BTreeMap<i64, Job> = BTreeMap::new();
    // Which snapshot is poor is not known yet.
    let mut uncounted = HashSet::new();
    for row in rows {
        if row.uncounted {
            uncounted.insert(row.job_id);
        }
        let retention = Retention {
            keep_last: row.keep_last,
            keep_days: row.keep_days,
        };
        let job = jobs.entry(row.job_id).or_insert_with(|| Job {
            retention,
            snapshots: Vec::new(),
            compared: row.compared,
            last_alarm: row.last_alarm,
        });
        job.snapshots.push(Snapshot {
            id: row.id,
            full: row.full,
            complete: row.complete,
            files: row.files,
            started_ms: row.started_ms,
            local: row.local,
            kept: row.marked,
        });
    }
    jobs.retain(|job, _| !uncounted.contains(job));
    let surplus = |job: Job| {
        let measures = job.measures(now_ms);
        let mut going = not_kept(&job.retention, &job.snapshots, now_ms);
        going.retain(|id| !measures.contains(id));
        going
    };
    Ok(jobs.into_values().flat_map(surplus).collect())
}

/// Those of one job, newest first, that nothing keeps.
///
/// A snapshot of an empty folder or of a drive that was gone must not push out those that still
/// have the files. So each rule is applied twice: to all snapshots, and to the sound ones alone.
/// A poor one may take up room for a while, but it never costs a sound one. And `keep_last` never
/// lets one go that is younger than [`KEEP_LAST_FLOOR_MS`]: a device decides how often it runs.
/// Nor does one that somebody at the device started take the room of another in `keep_last`.
/// One that the admin keeps stays and takes no room either; it still shows what a sound one has.
fn not_kept(retention: &Retention, snapshots: &[Snapshot], now_ms: i64) -> Vec<i64> {
    if *retention == Retention::default() {
        return Vec::new();
    }
    let most = snapshots.iter().map(|one| one.files).max().unwrap_or(0);
    let sound = |one: &Snapshot| {
        most == 0 || (one.files > 0 && (one.complete || one.files.saturating_mul(2) >= most))
    };
    let all: Vec<&Snapshot> = snapshots.iter().filter(|one| !one.kept).collect();
    let sound: Vec<&Snapshot> = all.iter().copied().filter(|one| sound(one)).collect();
    let mut kept = HashSet::new();
    if retention.keep_last.is_some() {
        // By the server's clock, which also set when each run started.
        let floor = now_ms.saturating_sub(KEEP_LAST_FLOOR_MS);
        let young = all.iter().filter(|one| one.started_ms >= floor);
        kept.extend(young.map(|one| one.id));
    }
    for group in [&all, &sound] {
        // The newest, and the newest full one: differential backups build upon that.
        let newest = [group.first(), group.iter().find(|one| one.full)];
        kept.extend(newest.into_iter().flatten().map(|one| one.id));
        if let Some(count) = retention.keep_last {
            let count = count as usize;
            kept.extend(group.iter().take(count).map(|one| one.id));
            let others = group.iter().filter(|one| !one.local);
            kept.extend(others.take(count).map(|one| one.id));
        }
        if let Some(days) = retention.keep_days {
            let days = i64::from(days) * DAY_MS;
            // Counted from the last backup and not from today: a computer that is off keeps what it
            // has. One from the future was made with a wrong clock and is no measure.
            let mut past = group.iter().filter(|one| one.started_ms <= now_ms);
            let last = past.next().map(|one| one.started_ms);
            // After a long break, or a jump of the clock, the first new one does not yet push out
            // everything from before.
            let before = past.next().map(|one| one.started_ms);
            let since = match (last, before) {
                (Some(last), Some(before)) if last - before > days => before - days,
                (Some(last), _) => last - days,
                // All of them are from the future.
                (None, _) => i64::MIN,
            };
            let recent = group.iter().filter(|one| one.started_ms >= since);
            kept.extend(recent.map(|one| one.id));
        }
    }
    all.iter()
        .map(|one| one.id)
        .filter(|id| !kept.contains(id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One a day with 100 files, the newest first, numbered by day. Full ones every seventh day.
    fn daily(days: i64) -> Vec<Snapshot> {
        (1..=days)
            .rev()
            .map(|day| Snapshot {
                id: day,
                full: day % 7 == 1,
                complete: true,
                files: 100,
                started_ms: day * DAY_MS,
                local: false,
                kept: false,
            })
            .collect()
    }

    fn kept(keep_last: Option<u32>, keep_days: Option<u32>, all: &[Snapshot]) -> Vec<i64> {
        let retention = Retention {
            keep_last,
            keep_days,
        };
        let gone = not_kept(&retention, all, 1000 * DAY_MS);
        let ids = all.iter().map(|one| one.id);
        ids.filter(|id| !gone.contains(id)).collect()
    }

    #[test]
    fn a_snapshot_stays_when_any_rule_keeps_it() {
        let all = daily(20);
        assert_eq!(kept(None, None, &all).len(), 20, "no rule, nothing goes");
        assert_eq!(kept(Some(3), None, &all), [20, 19, 18, 15]);
        assert_eq!(kept(None, Some(2), &all), [20, 19, 18, 15]);
        assert_eq!(kept(Some(2), Some(6), &all), [20, 19, 18, 17, 16, 15, 14]);
        assert_eq!(kept(Some(100), Some(1), &all).len(), 20);
        assert_eq!(kept(Some(1), Some(100_000), &all).len(), 20);
        assert!(kept(Some(1), None, &[]).is_empty());
    }

    /// A device that was taken over starts one run after the other.
    #[test]
    fn keep_last_lets_nothing_go_that_is_younger_than_two_weeks() {
        let now = 1000 * DAY_MS;
        let hour = DAY_MS / 24;
        // One an hour for four weeks, the newest now.
        let all: Vec<Snapshot> = (0..24 * 28)
            .map(|age| Snapshot {
                id: 1000 - age,
                full: age == 24 * 28 - 1,
                complete: true,
                files: 100,
                started_ms: now - age * hour,
                local: false,
                kept: false,
            })
            .collect();
        let retention = Retention {
            keep_last: Some(1),
            keep_days: None,
        };
        let gone = not_kept(&retention, &all, now);
        let young = |id: &i64| {
            all.iter()
                .any(|one| one.id == *id && now - one.started_ms <= KEEP_LAST_FLOOR_MS)
        };
        assert_eq!(
            gone.len(),
            24 * 14 - 2,
            "only those beyond two weeks go, but the full one"
        );
        assert!(!gone.iter().any(young));
        // Two weeks later the rule alone decides again.
        let later = not_kept(&retention, &all, now + KEEP_LAST_FLOOR_MS + DAY_MS);
        assert_eq!(later.len(), all.len() - 2);
    }

    /// Any program of any user of the device may start a backup once a minute.
    #[test]
    fn what_somebody_at_the_device_starts_pushes_nothing_out() {
        let mut all = daily(30);
        for one in &mut all[..10] {
            one.local = true;
        }
        let kept = kept(Some(3), None, &all);
        assert_eq!(kept, [30, 29, 28, 20, 19, 18]);
        // Without any other, the rule counts them like all.
        for one in &mut all {
            one.local = true;
        }
        assert_eq!(super::tests::kept(Some(3), None, &all), [30, 29, 28]);
    }

    #[test]
    fn one_that_the_admin_keeps_stays_and_takes_no_room() {
        let mut all = daily(20);
        for index in [0, 1, 12] {
            all[index].kept = true;
        }
        assert_eq!(kept(Some(2), None, &all), [20, 19, 18, 17, 15, 8]);
        assert_eq!(kept(None, Some(1), &all), [20, 19, 18, 17, 15, 8]);
    }

    #[test]
    fn the_newest_and_the_newest_full_one_always_stay() {
        let all = daily(20);
        assert_eq!(kept(Some(1), None, &all), [20, 15]);
    }

    #[test]
    fn neither_a_wrong_clock_nor_a_long_break_empties_a_job() {
        let mut all = daily(5);
        // The newest one says it is from a year that has not come.
        all[0].started_ms = 2000 * DAY_MS;
        assert_eq!(kept(None, Some(10), &all), [5, 4, 3, 2, 1]);
        // A year later: the first new one, and the second.
        let next = |id, day| Snapshot {
            id,
            started_ms: day * DAY_MS,
            ..daily(1)[0]
        };
        let mut all = daily(5);
        all.insert(0, next(6, 400));
        assert_eq!(kept(None, Some(10), &all), [6, 5, 4, 3, 2, 1]);
        all.insert(0, next(7, 401));
        assert_eq!(kept(None, Some(10), &all), [7, 6]);
        for one in &mut all {
            one.started_ms += 5000 * DAY_MS;
        }
        assert_eq!(kept(None, Some(1), &all).len(), 7);
    }

    /// A drive that was away for weeks, or somebody emptied the folder.
    #[test]
    fn poor_snapshots_never_push_out_sound_ones() {
        for (files, complete) in [(0, true), (0, false), (49, false)] {
            let mut all = daily(20);
            for one in &mut all[..10] {
                (one.files, one.complete) = (files, complete);
            }
            // Days 11 to 20 are poor; the last full one of them is day 15, of the others day 8.
            assert_eq!(kept(Some(3), None, &all), [20, 19, 18, 15, 10, 9, 8]);
            assert_eq!(kept(None, Some(1), &all), [20, 19, 15, 10, 9, 8]);
        }
    }

    /// A file that is always locked must not keep everything for ever.
    #[test]
    fn lasting_warnings_and_fewer_files_without_a_warning_count_as_sound() {
        let mut all = daily(20);
        for one in &mut all {
            one.complete = false;
        }
        assert_eq!(kept(Some(3), None, &all), [20, 19, 18, 15]);
        let mut all = daily(20);
        for one in &mut all[..10] {
            one.files = 1;
        }
        assert_eq!(kept(Some(3), None, &all), [20, 19, 18, 15]);
    }
}
