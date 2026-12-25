//! What changed between two backups, and the alarm when it is unusually much at once (ADR 0006).
//!
//! Both lists are sorted by `compare_paths`, so they are read side by side, one page of each in
//! memory. The numbers are the server's own: a device that was taken over can say anything.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::ease::{Change, ChangeKind, ChangesPage, MAX_CHANGES};
use hangar_backup_protocol::watch::Alarm;
use hangar_backup_protocol::{compare_paths, Entry, EntryKind};
use sqlx::SqliteConnection;

use super::concerns::{self, Findings, Watched};
use super::objects::{ObjectError, ObjectName};
use super::runs::object_name;
use super::{count_files, read_page, Store, StoreError};
use crate::names::{from_json, parse};
use crate::person::{in_scope, Person};

/// An alarm takes at least this many files, and this part of all, in percent.
const ALARM_FILES: u64 = 100;
const ALARM_PERCENT: u64 = 40;
/// A small job never has that many. There it takes that nearly everything went: so many files more
/// went than came, and this part of all.
const LOSS_FILES: u64 = 10;
const LOSS_PERCENT: u64 = 80;
/// How much older the backup is that each new one is compared with besides the one before: files
/// that are encrypted a few at a time stay below the threshold from one backup to the next.
const BASE_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// After the disk did not read, a backup is compared again after a minute, then after twice as
/// long each time.
const COMPARE_AGAIN: Duration = Duration::from_secs(60);
const MAX_COMPARE_AGAIN: Duration = Duration::from_secs(60 * 60);
/// Pages of both lists that one answer with changes reads, so no request holds the server for long.
const MAX_LISTS_READ: usize = 100;

/// One path that is not the same in both backups.
#[derive(Debug, Clone, Copy)]
pub enum Difference<'a> {
    Added(&'a Entry),
    Changed { before: &'a Entry, after: &'a Entry },
    Removed(&'a Entry),
}

/// The file list of one backup, page after page.
pub(super) struct List<'a> {
    store: &'a Store,
    snapshot: i64,
    pages: std::vec::IntoIter<(ObjectName, Option<u32>)>,
    /// How many there are.
    length: usize,
    /// What is left of the page read last.
    open: std::vec::IntoIter<Entry>,
    /// Pages read so far.
    reads: usize,
}

impl<'a> List<'a> {
    pub(super) async fn open(
        store: &'a Store,
        connection: &mut SqliteConnection,
        snapshot: i64,
    ) -> Result<Self, StoreError> {
        let expected: u32 =
            sqlx::query_scalar("SELECT pages FROM runs WHERE id = ? AND has_snapshot = 1")
                .bind(snapshot)
                .fetch_optional(&mut *connection)
                .await?
                .ok_or(StoreError::NoSnapshot(snapshot))?;
        let rows: Vec<(Vec<u8>, Option<u32>)> =
            sqlx::query_as("SELECT object, files FROM run_pages WHERE run_id = ? ORDER BY page")
                .bind(snapshot)
                .fetch_all(&mut *connection)
                .await?;
        if u32::try_from(rows.len()) != Ok(expected) {
            return Err(StoreError::PagesMissing(snapshot));
        }
        let pages: Vec<_> = rows
            .into_iter()
            .map(|(object, files)| Ok((object_name(object)?, files)))
            .collect::<Result<_, StoreError>>()?;
        Ok(Self {
            store,
            snapshot,
            length: pages.len(),
            pages: pages.into_iter(),
            open: Vec::new().into_iter(),
            reads: 0,
        })
    }

    /// Goes to the first entry that is not `before`, which must be true up to some place in the
    /// list and false from there on.
    pub(super) async fn seek(
        &mut self,
        before: &(impl Fn(&str) -> bool + Sync),
    ) -> Result<(), StoreError> {
        let (mut low, mut high) = (0, self.pages.len());
        while low < high {
            let middle = low + (high - low) / 2;
            let page = self.pages.as_slice()[middle].0;
            match self.read(page).await?.last() {
                Some(last) if !before(&last.path) => high = middle,
                _ => low = middle + 1,
            }
        }
        self.pages.by_ref().take(low).for_each(drop);
        self.fill().await?;
        while self.first().is_some_and(|entry| before(&entry.path)) {
            self.open.next();
        }
        Ok(())
    }

    pub(super) async fn next(&mut self) -> Result<Option<Entry>, StoreError> {
        self.fill().await?;
        Ok(self.open.next())
    }

    /// What is left of the page the list is at, or the next one; `None` at the end.
    pub(super) async fn take_page(&mut self) -> Result<Option<Vec<Entry>>, StoreError> {
        self.fill().await?;
        let entries: Vec<Entry> = std::mem::take(&mut self.open).collect();
        Ok((!entries.is_empty()).then_some(entries))
    }

    /// How many pages lie behind, counting the one it is at.
    pub(super) fn position(&self) -> usize {
        self.length - self.pages.len()
    }

    /// Passes over so many pages unread, right after it was opened.
    pub(super) fn skip(&mut self, pages: usize) {
        self.pages.by_ref().take(pages).for_each(drop);
    }

    /// The page that comes next, when the last one is read to its end.
    fn next_page(&self) -> Option<(ObjectName, Option<u32>)> {
        match self.open.as_slice() {
            [] => self.pages.as_slice().first().copied(),
            _ => None,
        }
    }

    async fn read(&self, page: ObjectName) -> Result<Vec<Entry>, StoreError> {
        let (pages, snapshot) = (self.store.pages.clone(), self.snapshot);
        self.store
            .work(move || read_page(&pages, snapshot, page))
            .await
    }

    /// Reads on until there is an entry to look at or the list ends.
    pub(super) async fn fill(&mut self) -> Result<(), StoreError> {
        while self.open.as_slice().is_empty() {
            let Some((page, _)) = self.pages.next() else {
                return Ok(());
            };
            self.open = self.read(page).await?.into_iter();
            self.reads += 1;
        }
        Ok(())
    }

    pub(super) fn first(&self) -> Option<&Entry> {
        self.open.as_slice().first()
    }
}

/// Whether what a restore would write differs: times and rights alone do not count.
fn differs(before: &EntryKind, after: &EntryKind) -> bool {
    match (before, after) {
        (EntryKind::File { chunks: a, .. }, EntryKind::File { chunks: b, .. }) => a != b,
        (EntryKind::Directory, EntryKind::Directory) => false,
        (EntryKind::Symlink { .. }, EntryKind::Symlink { .. }) => before != after,
        _ => true,
    }
}

pub(super) fn is_file(entry: &Entry) -> bool {
    matches!(entry.kind, EntryKind::File { .. })
}

/// Two backups side by side.
struct Pairs<'a> {
    old: List<'a>,
    new: List<'a>,
}

enum Step {
    /// A page both have, passed over, with the number of its files where that is known.
    Shared(ObjectName, Option<u32>),
    /// What the earlier and the later one have at the same path; one of the two is there.
    Pair(Option<Entry>, Option<Entry>),
    End,
}

impl<'a> Pairs<'a> {
    async fn open(store: &'a Store, before: i64, after: i64) -> Result<Self, StoreError> {
        // Both as they are at one moment: a backup deleted in between must not look damaged.
        let mut tx = store.db.pool.begin().await?;
        Ok(Self {
            old: List::open(store, &mut tx, before).await?,
            new: List::open(store, &mut tx, after).await?,
        })
    }

    async fn next(&mut self) -> Result<Step, StoreError> {
        // Backups share the pages that did not change.
        if let (Some((page, count)), Some((same, _))) = (self.old.next_page(), self.new.next_page())
        {
            if page == same {
                self.old.pages.next();
                self.new.pages.next();
                return Ok(Step::Shared(page, count));
            }
        }
        self.old.fill().await?;
        self.new.fill().await?;
        let order = match (self.old.first(), self.new.first()) {
            (None, None) => return Ok(Step::End),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (Some(a), Some(b)) => compare_paths(&a.path, &b.path),
        };
        let gone = order.is_le().then(|| self.old.open.next()).flatten();
        let come = order.is_ge().then(|| self.new.open.next()).flatten();
        Ok(Step::Pair(gone, come))
    }
}

fn difference<'a>(gone: Option<&'a Entry>, come: Option<&'a Entry>) -> Option<Difference<'a>> {
    match (gone, come) {
        (Some(before), Some(after)) => {
            differs(&before.kind, &after.kind).then_some(Difference::Changed { before, after })
        }
        (Some(before), None) => Some(Difference::Removed(before)),
        (None, Some(after)) => Some(Difference::Added(after)),
        (None, None) => None,
    }
}

fn change(difference: Difference<'_>) -> Change {
    let (what, entry) = match difference {
        Difference::Added(entry) => (ChangeKind::Added, entry),
        Difference::Changed { after, .. } => (ChangeKind::Changed, after),
        Difference::Removed(entry) => (ChangeKind::Removed, entry),
    };
    let size_before = match difference {
        Difference::Changed { before, .. } => match before.kind {
            EntryKind::File { size, .. } => Some(size),
            EntryKind::Directory | EntryKind::Symlink { .. } => None,
        },
        Difference::Added(_) | Difference::Removed(_) => None,
    };
    Change {
        path: entry.path.clone(),
        what,
        kind: (&entry.kind).into(),
        size_before,
        modified_ns: entry.modified_ns,
    }
}

impl Store {
    /// Tells every difference between two backups of files, in the order of their lists, and
    /// returns how many files the earlier one has.
    pub async fn compare(
        &self,
        before: i64,
        after: i64,
        mut tell: impl FnMut(Difference<'_>) + Send,
    ) -> Result<u64, StoreError> {
        let mut pairs = Pairs::open(self, before, after).await?;
        let mut files = 0;
        loop {
            match pairs.next().await? {
                Step::End => return Ok(files),
                Step::Shared(page, count) => {
                    files += u64::from(match count {
                        Some(count) => count,
                        None => count_files(&pairs.old.read(page).await?),
                    });
                }
                Step::Pair(gone, come) => {
                    files += u64::from(gone.as_ref().is_some_and(is_file));
                    if let Some(difference) = difference(gone.as_ref(), come.as_ref()) {
                        tell(difference);
                    }
                }
            }
        }
    }

    /// The differences between two backups of one job for the web interface, from behind `after` on,
    /// which an earlier answer named as `next`. Times and rights alone are no change.
    pub async fn changes(
        &self,
        who: Person,
        since: i64,
        snapshot: i64,
        after: Option<&str>,
    ) -> Result<ChangesPage, StoreError> {
        let mut jobs = Vec::new();
        for id in [since, snapshot] {
            let row: Option<(i64, bool)> = sqlx::query_as(concat!(
                "SELECT job_id, json_type(settings, '$.image') IS NOT NULL
                 FROM runs JOIN jobs ON jobs.id = job_id
                 WHERE runs.id = ?1 AND has_snapshot = 1 AND ",
                in_scope!("runs.device_id", "?2")
            ))
            .bind(id)
            .bind(who.member_id())
            .fetch_optional(&self.db.pool)
            .await?;
            let (job, image) = row.ok_or(StoreError::NoSnapshot(id))?;
            if image {
                return Err(StoreError::NoFiles);
            }
            jobs.push(job);
        }
        if since >= snapshot || jobs[0] != jobs[1] {
            return Err(StoreError::NotComparable);
        }
        let _turn = self
            .searches
            .acquire()
            .await
            .map_err(|_| StoreError::Stopping)?;
        let mut pairs = Pairs::open(self, since, snapshot).await?;
        if let Some(after) = after {
            let passed = |path: &str| compare_paths(path, after).is_le();
            pairs.old.seek(&passed).await?;
            pairs.new.seek(&passed).await?;
        }
        let begin = pairs.old.reads + pairs.new.reads;
        let mut page = ChangesPage {
            changes: Vec::new(),
            next: None,
        };
        loop {
            let (gone, come) = match pairs.next().await? {
                Step::End => return Ok(page),
                Step::Shared(..) => continue,
                Step::Pair(gone, come) => (gone, come),
            };
            let told = difference(gone.as_ref(), come.as_ref()).map(change);
            page.changes.extend(told);
            let reads = pairs.old.reads + pairs.new.reads - begin;
            let read_through = pairs.old.first().is_none() || pairs.new.first().is_none();
            if page.changes.len() >= MAX_CHANGES || (reads >= MAX_LISTS_READ && read_through) {
                // Everything up to here is passed in both lists.
                page.next = gone.or(come).map(|entry| entry.path);
                return Ok(page);
            }
        }
    }

    /// Compares each new backup with the one before it and with an older one, and raises an alarm
    /// where it has to. What is raised is in the database when this returns.
    pub async fn compare_new(&self) -> Result<(), StoreError> {
        // A backup that was deleted before its turn is no longer of interest.
        sqlx::query("UPDATE runs SET to_compare = 0 WHERE to_compare = 1 AND has_snapshot = 0")
            .execute(&self.db.pool)
            .await?;
        let waiting: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM runs WHERE to_compare = 1 ORDER BY id")
                .fetch_all(&self.db.pool)
                .await?;
        self.put_off().retain(|run, _| waiting.contains(run));
        for run in waiting {
            let resting = |put_off: &PutOff| put_off.until > Instant::now();
            if self.put_off().get(&run).is_some_and(resting) {
                continue;
            }
            match self.compare_one(run).await {
                Ok(()) => {}
                // One of the two was deleted in this moment: the next round looks again.
                Err(StoreError::NoSnapshot(_)) => {}
                Err(error @ (StoreError::Database(_) | StoreError::Stopping)) => return Err(error),
                // The disk does not read right now, which says nothing about the backup. It keeps
                // waiting, and with it retention, so no good backup goes meanwhile.
                Err(error) => {
                    let mut put_off = self.put_off();
                    let tries = put_off.get(&run).map_or(0, |put_off| put_off.tries);
                    let pause = COMPARE_AGAIN
                        .saturating_mul(1 << tries.min(16))
                        .min(MAX_COMPARE_AGAIN);
                    let until = Instant::now() + pause;
                    let tries = tries.saturating_add(1);
                    put_off.insert(run, PutOff { until, tries });
                    drop(put_off);
                    let minutes = pause.as_secs() / 60;
                    eprintln!(
                        "error: comparing backup {run} with earlier ones, again in {minutes} \
                         minutes: {error}"
                    );
                }
            }
        }
        Ok(())
    }

    fn put_off(&self) -> MutexGuard<'_, HashMap<i64, PutOff>> {
        self.compare_later
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Done without an alarm only when there is none, or when nobody can tell: the list of `run`
    /// itself is damaged, or no earlier backup is readable. A damaged list to compare with is
    /// replaced by another one.
    async fn compare_one(&self, run: i64) -> Result<(), StoreError> {
        let job: Option<Compared> = sqlx::query_as(
            "SELECT jobs.id AS job, started_ms, chosen_ms,
               (SELECT COALESCE(MAX(run_id), 0) FROM alarms JOIN runs AS own ON own.id = run_id
                WHERE own.job_id = jobs.id) AS last_alarm,
               platform, COALESCE(json_extract(settings, '$.paths'), '[]') AS paths
             FROM runs JOIN jobs ON jobs.id = job_id JOIN devices ON devices.id = jobs.device_id
             WHERE runs.id = ?",
        )
        .bind(run)
        .fetch_optional(&self.db.pool)
        .await?;
        let Some(Compared {
            job,
            started_ms,
            chosen_ms,
            last_alarm,
            platform,
            paths,
        }) = job
        else {
            return Ok(());
        };
        let unseen = Watched::new(parse(&platform)?, from_json(&paths)?);
        let earlier: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, started_ms FROM runs
             WHERE job_id = ? AND id < ? AND has_snapshot = 1 ORDER BY id DESC",
        )
        .bind(job)
        .bind(run)
        .fetch_all(&self.db.pool)
        .await?;
        let before: Vec<_> = (0..earlier.len()).collect();
        let base = base(&earlier, last_alarm, started_ms).map(|at| {
            // Older ones first, then the younger ones, the oldest of them first.
            let since = earlier.partition_point(|(id, _)| *id >= last_alarm);
            (at..since).chain((0..at).rev()).collect()
        });
        let mut seen: HashMap<usize, Option<Raised>> = HashMap::new();
        let mut trouble = None;
        // What the backup before it says about the job.
        let mut findings = None;
        for candidates in [before, base.unwrap_or_default()] {
            for at in candidates {
                let outcome = match seen.get(&at) {
                    // Readable, and nothing unusual.
                    Some(Some(_)) => break,
                    Some(None) => continue,
                    None => {
                        let mut watched = unseen.clone();
                        let touched = self.touched(run, earlier[at], chosen_ms, &mut watched);
                        let touched = touched.await;
                        if touched.is_ok() && findings.is_none() {
                            let chosen_anew = chosen_ms > earlier[at].1;
                            findings = Some(self.found(run, watched, chosen_anew).await?);
                        }
                        touched
                    }
                };
                match outcome {
                    Ok(raised) if is_alarm(&raised) => {
                        return self.compared(run, Some(raised), findings).await;
                    }
                    Ok(raised) => {
                        seen.insert(at, Some(raised));
                        break;
                    }
                    Err(error) => match self.broken(run, &error).await? {
                        Broken::New => {
                            eprintln!("error: backup {run} cannot be compared: {error}");
                            return self.compared(run, None, None).await;
                        }
                        Broken::Earlier => {
                            eprintln!("error: backup {run} is compared with another one: {error}");
                            seen.insert(at, None);
                        }
                        // The other comparison may still find something.
                        Broken::Unknown => {
                            trouble = Some(error);
                            break;
                        }
                    },
                }
            }
        }
        match trouble {
            Some(error) => Err(error),
            None => self.compared(run, None, findings).await,
        }
    }

    /// See [`Store::findings`]. A page of the new list that both backups have was not read so far, and
    /// one that is damaged says nothing about the folders.
    async fn found(
        &self,
        run: i64,
        watched: Watched,
        chosen_anew: bool,
    ) -> Result<Findings, StoreError> {
        match self.findings(run, watched, chosen_anew).await {
            Ok(findings) => Ok(findings),
            Err(error) => match self.broken(run, &error).await? {
                Broken::New | Broken::Earlier => Ok(Findings::default()),
                Broken::Unknown => Err(error),
            },
        }
    }

    /// What `run` did to the files of an earlier backup, given with its start.
    async fn touched(
        &self,
        run: i64,
        (before, before_ms): (i64, i64),
        chosen_ms: i64,
        watched: &mut Watched,
    ) -> Result<Raised, StoreError> {
        let (mut changed, mut removed, mut added) = (0, 0, 0);
        // New files do not count: a job may grow as much as it likes.
        let total = self
            .compare(before, run, |difference| {
                watched.tell(&difference);
                match difference {
                    Difference::Changed { before, .. } if is_file(before) => changed += 1,
                    Difference::Removed(entry) if is_file(entry) => removed += 1,
                    Difference::Added(entry) if is_file(entry) => added += 1,
                    _ => {}
                }
            })
            .await?;
        // What the admin no longer backs up is not lost.
        if chosen_ms > before_ms {
            removed = 0;
        }
        Ok(Raised {
            changed,
            removed,
            added,
            total,
            before,
        })
    }

    /// Whose list is damaged when `run` could not be compared.
    async fn broken(&self, run: i64, error: &StoreError) -> Result<Broken, StoreError> {
        let (snapshot, page) = match error {
            StoreError::PagesMissing(snapshot) => (*snapshot, None),
            StoreError::FileList {
                snapshot,
                source: ObjectError::Missing(page) | ObjectError::Damaged(page),
            } => (*snapshot, Some(*page)),
            _ => return Ok(Broken::Unknown),
        };
        if snapshot == run {
            return Ok(Broken::New);
        }
        // Backups share pages, and one that is read for both is reported for the earlier one.
        let Some(page) = page else {
            return Ok(Broken::Earlier);
        };
        let shared: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM run_pages WHERE run_id = ? AND object = ?)",
        )
        .bind(run)
        .bind(page.as_bytes().as_slice())
        .fetch_one(&self.db.pool)
        .await?;
        Ok(if shared { Broken::New } else { Broken::Earlier })
    }

    async fn compared(
        &self,
        run: i64,
        alarm: Option<Raised>,
        findings: Option<Findings>,
    ) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("UPDATE runs SET to_compare = 0 WHERE id = ?")
            .bind(run)
            .execute(&mut *tx)
            .await?;
        concerns::note(&mut tx, run, &findings.unwrap_or_default()).await?;
        if let Some(alarm) = alarm {
            // Nothing when the job is gone meanwhile, with its run.
            sqlx::query(
                "INSERT INTO alarms (run_id, changed, removed, total, before, raised_ms)
                 SELECT id, ?, ?, ?, ?, ? FROM runs WHERE id = ? ON CONFLICT DO NOTHING",
            )
            .bind(number(alarm.changed))
            .bind(number(alarm.removed))
            .bind(number(alarm.total))
            .bind(alarm.before)
            .bind(crate::clock::now_ms())
            .bind(run)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The open alarms, newest first.
    pub async fn alarms(&self) -> Result<Vec<Alarm>, StoreError> {
        let rows: Vec<AlarmRow> = sqlx::query_as(
            "SELECT run_id, runs.job_id, runs.started_ms, changed, removed, total,
                    earlier.id AS before
             FROM alarms JOIN runs ON runs.id = run_id
               LEFT JOIN runs AS earlier ON earlier.id = before AND earlier.has_snapshot = 1
             WHERE dismissed_ms IS NULL ORDER BY run_id DESC",
        )
        .fetch_all(&self.db.pool)
        .await?;
        let alarm = |row: AlarmRow| Alarm {
            id: row.run_id,
            job_id: row.job_id,
            at: row.started_ms / 1000,
            changed: row.changed.unsigned_abs(),
            removed: row.removed.unsigned_abs(),
            total: row.total.unsigned_abs(),
            before: row.before,
        };
        Ok(rows.into_iter().map(alarm).collect())
    }

    /// The admin has looked: retention of the job goes on. The same answer again is fine.
    pub async fn dismiss_alarm(&self, run: i64) -> Result<(), StoreError> {
        let known = sqlx::query(
            "UPDATE alarms SET dismissed_ms = COALESCE(dismissed_ms, ?) WHERE run_id = ?",
        )
        .bind(crate::clock::now_ms())
        .bind(run)
        .execute(&self.db.pool)
        .await?
        .rows_affected();
        (known == 1)
            .then_some(())
            .ok_or(StoreError::NoSnapshot(run))
    }
}

/// A backup to compare, with what counts of its job.
#[derive(sqlx::FromRow)]
struct Compared {
    job: i64,
    started_ms: i64,
    chosen_ms: i64,
    last_alarm: i64,
    platform: String,
    /// As JSON.
    paths: String,
}

#[derive(sqlx::FromRow)]
struct AlarmRow {
    run_id: i64,
    job_id: i64,
    started_ms: i64,
    changed: i64,
    removed: i64,
    total: i64,
    before: Option<i64>,
}

/// A backup that could not be compared because the disk did not read.
pub(super) struct PutOff {
    until: Instant,
    tries: u32,
}

/// Whose list cannot be read.
enum Broken {
    New,
    Earlier,
    /// No damage: the disk did not read.
    Unknown,
}

struct Raised {
    changed: u64,
    removed: u64,
    added: u64,
    total: u64,
    before: i64,
}

/// Which of the backups of a job, given with their start and newest first, one from `at_ms` is
/// compared with besides the one before: the newest that is old enough, or else the oldest. None
/// from before the last alarm: what the admin was told of is not told again.
pub(super) fn base(backups: &[(i64, i64)], last_alarm: i64, at_ms: i64) -> Option<usize> {
    let since = backups.partition_point(|(id, _)| *id >= last_alarm);
    let old_enough = |(_, started_ms): &(i64, i64)| *started_ms <= at_ms - BASE_AGE_MS;
    let backups = &backups[..since];
    let found = backups.iter().position(old_enough);
    found.or(backups.len().checked_sub(1))
}

fn is_alarm(raised: &Raised) -> bool {
    let is_part =
        |files: u64, percent| files.saturating_mul(100) >= raised.total.saturating_mul(percent);
    let touched = raised.changed + raised.removed;
    // A folder whose few files are replaced by others each day lost nothing.
    let lost = raised.removed.saturating_sub(raised.added);
    (touched >= ALARM_FILES && is_part(touched, ALARM_PERCENT))
        || (lost >= LOSS_FILES && is_part(lost, LOSS_PERCENT))
}

fn number(count: u64) -> i64 {
    i64::try_from(count).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alarm_takes_many_files_and_a_large_part() {
        let raised = |changed, removed, added, total| Raised {
            changed,
            removed,
            added,
            total,
            before: 1,
        };
        let is_alarm = |changed, removed, added, total| {
            super::is_alarm(&raised(changed, removed, added, total))
        };
        assert!(!is_alarm(99, 0, 0, 99), "too few");
        assert!(is_alarm(60, 40, 0, 100));
        assert!(is_alarm(100, 0, 0, 250));
        assert!(!is_alarm(100, 0, 0, 251), "less than 40 percent");
        assert!(!is_alarm(0, 0, 0, 0));
        // A small job: nearly everything went.
        assert!(is_alarm(0, 10, 0, 12));
        assert!(!is_alarm(0, 9, 0, 9), "too few");
        assert!(!is_alarm(0, 10, 0, 13), "less than 80 percent");
        assert!(!is_alarm(0, 30, 30, 30), "others came in their place");
        assert!(is_alarm(0, 30, 6, 30));
    }

    #[test]
    fn the_older_measure_is_a_week_old_or_the_oldest() {
        const DAY: i64 = BASE_AGE_MS / 7;
        let backups = [(9, 20 * DAY), (6, 14 * DAY), (5, 13 * DAY), (2, DAY)];
        let base = |alarm, day| base(&backups, alarm, day * DAY).map(|at| backups[at].0);
        assert_eq!(base(0, 21), Some(6));
        assert_eq!(base(0, 20), Some(5));
        assert_eq!(base(0, 3), Some(2), "none is old enough");
        assert_eq!(base(6, 20), Some(6), "not from before the alarm");
        assert_eq!(base(10, 20), None);
        assert_eq!(super::base(&[], 0, 0), None);
    }
}
