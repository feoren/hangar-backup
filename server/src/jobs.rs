//! Jobs and the history of runs.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use hangar_backup_protocol::admin::{
    DayFigures, Expected, Overview, PastRun, Run, HISTORY_DAYS, MAX_STATISTICS_DAYS,
};
use hangar_backup_protocol::agent::{
    AgentConfig, Command, FEATURE_DISKS, FEATURE_DRIVES, FEATURE_HOOKS, FEATURE_IMAGE, FEATURE_WAKE,
};
use hangar_backup_protocol::disk::DiskId;
use hangar_backup_protocol::ease::HeldJob;
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::{JobStorage, StorageDay, StorageFigures};
use hangar_backup_protocol::{
    is_below, reason, BackupKind, Job, JobError, JobSettings, Reason, Retention, RunStats,
    Schedule, Trigger,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::activity::note;
use crate::clock::now_ms;
use crate::commands::trials::newest;
use crate::commands::Commands;
use crate::confirmed::Asked;
use crate::devices::{has_feature, limits_of, PauseRow};
use crate::names::{from_json, is_whole, name, parse, to_json};
use crate::person::{in_scope, Person};
use crate::store::{is_detached, Going, LockClock, Report, SealError};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_RUNS: u32 = 200;
/// Per job, so many runs cannot make the overview slow or push those of other jobs out of it.
const MAX_HISTORY: u32 = 1000;

/// A run a pause ended failed only by its state: it is made again after the pause.
macro_rules! is_postponed {
    () => {
        "(state = 'failed' AND stopped_for IS 'paused')"
    };
}

/// Every column of [`RunRow`].
macro_rules! run_columns {
    () => {
        concat!(
            "SELECT runs.id, job_id, json_extract(settings, '$.name') AS job_name,
            runs.device_id, devices.name AS device_name, kind, started_by, local,
            connected, state, state = 'running' AND held AS held, ",
            is_postponed!(),
            " AS postponed, started_ms, finished_ms, stats, has_snapshot, kept,
            has_snapshot AND runs.id IN (SELECT run_id FROM damaged_snapshots) AS damaged,
            json_type(settings, '$.image') IS NOT NULL AS image,
            (SELECT until_ms FROM snapshot_locks WHERE run_id = runs.id) AS locked_until_ms,
            CASE WHEN state = 'running' THEN
                (SELECT stats FROM runs AS earlier
                 WHERE earlier.job_id = runs.job_id AND earlier.has_snapshot = 1
                 ORDER BY earlier.id DESC LIMIT 1)
            END AS earlier_stats
     FROM runs JOIN jobs ON jobs.id = job_id JOIN devices ON devices.id = runs.device_id"
        )
    };
}

#[derive(sqlx::FromRow)]
struct PastRow {
    id: i64,
    job_id: i64,
    kind: String,
    state: String,
    started_ms: i64,
    has_snapshot: bool,
    files_skipped: i64,
    damaged: bool,
    postponed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum JobsError {
    #[error(transparent)]
    Settings(#[from] JobError),
    #[error("there is no such device, job, run or command")]
    Unknown,
    /// A session alone does not have the retention delete what it kept.
    #[error("keeping fewer backups needs the password")]
    Unconfirmed,
    #[error("a job keeps to the incremental or the differential backups it was made with")]
    Method,
    #[error("a job backs up files or an image, as it was made")]
    Content,
    #[error("this is the snapshot of an image; it goes back with an image restore")]
    IsImage,
    #[error("this is not the snapshot of an image")]
    NotImage,
    #[error("an image of that file or device is being read on the device right now")]
    InUse,
    #[error("the job is already running")]
    Running,
    #[error("the backups of this device are paused")]
    Paused,
    #[error("the backups of this device take as much as they may")]
    Quota,
    #[error("the server has no newer agent for this device")]
    NoUpdate,
    #[error("there is no backup of this job with a file in it yet")]
    NoBackup,
    #[error("a trial is made every 1 to 365 days")]
    TrialDays,
    #[error("jobs move to another device of the same platform, all of them from the one named, and a folder is an absolute path there")]
    Move,
    #[error("a restore takes at most 1000 valid paths")]
    Paths,
    #[error("the folder to look into is not an absolute path on that device")]
    Folder,
    #[error("the folder to restore to is not an absolute path on that device")]
    Target,
    #[error("files go back to their original place only on the same platform")]
    Platform,
    #[error("the agent of that device cannot restore this way yet")]
    Unsupported,
    #[error("the word or the clock for the name of a copy is not valid")]
    Copy,
    #[error("the device never said which folders and drives it has")]
    Never,
    #[error("at most 1000 valid paths of that device can be hidden")]
    Hidden,
    #[error("this id belongs to another move")]
    RequestUsed,
    #[error("too many restores already wait for this device")]
    TooMany,
    #[error("too many restores in an hour")]
    TooOften { seconds: u64 },
    #[error("the command is answered or withdrawn")]
    Over,
    #[error("a backup of this job is being restored")]
    Restoring,
    #[error("a backup of this job is locked; nobody can delete it yet")]
    Locked {
        /// Seconds since 1970.
        until: i64,
    },
    #[error("the access of that device was taken away")]
    Detached,
    #[error("the files of this job are still being restored to the device")]
    RestoringFiles,
    #[error("the agent has the order already and does not hear of a withdrawal")]
    Handed,
    #[error("this is no answer to that command")]
    Answer,
    #[error("the server stops")]
    Stopping,
    #[error("command {0} cannot be read")]
    Damaged(i64),
    #[error(transparent)]
    Seal(#[from] SealError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct Jobs {
    pool: SqlitePool,
    lock_clock: Arc<LockClock>,
}

/// What became of a run, as the web interface shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunResult {
    /// Its backup has gaps or is damaged, or it failed, but for one a pause only put off. A run
    /// somebody cancelled is none, nor is one whose backup was deleted since.
    Trouble,
    /// Its backup is there, whole and without gaps.
    Complete,
}

/// Which runs to list, newest first.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunFilter {
    pub device: Option<i64>,
    pub job: Option<i64>,
    pub result: Option<RunResult>,
    /// Only runs with a smaller id, for the next page.
    pub before: Option<i64>,
    pub limit: Option<u32>,
}

#[derive(sqlx::FromRow)]
struct RunRow {
    id: i64,
    job_id: i64,
    job_name: String,
    device_id: i64,
    device_name: String,
    kind: String,
    started_by: String,
    local: bool,
    connected: bool,
    state: String,
    held: bool,
    postponed: bool,
    started_ms: i64,
    finished_ms: Option<i64>,
    stats: String,
    has_snapshot: bool,
    kept: Option<String>,
    damaged: bool,
    image: bool,
    /// By the clock of the lock period.
    locked_until_ms: Option<i64>,
    /// Of the backup before, while this run goes on.
    earlier_stats: Option<String>,
}

/// What a device is told beside its jobs.
#[derive(sqlx::FromRow)]
struct ConfigRow {
    config_revision: i64,
    features: String,
    limits: String,
    wake: bool,
    #[sqlx(flatten)]
    pause: PauseRow,
}

/// Whether a rule deletes a backup that the one before it kept. A backup stays that any of its parts
/// keeps, and without any every one stays.
fn keeps_less(before: &Retention, after: &Retention) -> bool {
    let is_none = |rule: &Retention| rule.keep_last.is_none() && rule.keep_days.is_none();
    let less = |before: Option<u32>, after: Option<u32>| before > after;
    !is_none(after)
        && (is_none(before)
            || less(before.keep_last, after.keep_last)
            || less(before.keep_days, after.keep_days))
}

/// How many times as long the longest wait for a backup may get before it counts as much rarer. Half
/// as often is the first step nobody makes by accident, and to move a backup by some hours or days of
/// the week stays below it. It goes by the longest wait, not by how many there are: seven on a Monday
/// save less than one a day.
const MUCH_RARER: i64 = 2;

/// The longest time between two planned backups, `None` without a schedule.
pub(crate) fn longest_wait_ms(schedules: &[Schedule]) -> Option<i64> {
    const MINUTE_MS: i64 = 60 * 1000;
    let times: BTreeSet<i64> = schedules
        .iter()
        .flat_map(|schedule| {
            let minute = i64::from(schedule.minute) * MINUTE_MS;
            let days = schedule.weekdays.iter();
            days.map(move |day| i64::from(*day) * DAY_MS + minute)
        })
        .collect();
    // The last one of the week before.
    let mut before = times.last()? - 7 * DAY_MS;
    let mut longest = 0;
    for time in times {
        longest = longest.max(time - before);
        before = time;
    }
    Some(longest)
}

/// Whether a job that is on backs up much more rarely than before, or not any more when its drive is
/// there. The schedule and the drive each count by themselves: nobody knows when a drive comes.
fn is_much_rarer(before: &JobSettings, after: &JobSettings) -> bool {
    let schedule = match (
        longest_wait_ms(&before.schedules),
        longest_wait_ms(&after.schedules),
    ) {
        (Some(before), Some(after)) => after >= before * MUCH_RARER,
        (before, after) => before.is_some() && after.is_none(),
    };
    let drive = match (&before.on_connect, &after.on_connect) {
        (Some(before), Some(after)) => {
            before.volume != after.volume
                || i64::from(after.every_hours) >= i64::from(before.every_hours) * MUCH_RARER
        }
        (before, after) => before.is_some() && after.is_none(),
    };
    before.enabled && after.enabled && (schedule || drive)
}

/// Whether a program that ran with the backups does not any more, or another one does. What it did,
/// such as the export of a database, may be missing from the backups to come.
fn loses_program(before: &JobSettings, after: &JobSettings) -> bool {
    let programs = |job: &JobSettings| job.hooks.clone().unwrap_or_default();
    let (before, after) = (programs(before), programs(after));
    let gone = |before: Option<String>, after| before.is_some() && before != after;
    gone(before.before, after.before) || gone(before.after, after.after)
}

/// Whether something that a job backed up by itself is no longer in its backups to come, or comes much
/// later.
fn holds_less(before: &JobSettings, after: &JobSettings) -> bool {
    let is_in = |path: &String| {
        let mut folders = after.paths.iter();
        folders.any(|folder| path == folder || is_below(path, folder))
    };
    // Where a whole disk was seen last says nothing about what is read.
    let file = |job: &JobSettings| {
        let image = job.image.as_ref().filter(|image| image.disk.is_none());
        image.map(|image| image.source.clone())
    };
    !before.paths.iter().all(is_in)
        || after
            .excludes
            .iter()
            .any(|one| !before.excludes.contains(one))
        || file(before) != file(after)
        || is_much_rarer(before, after)
        || loses_program(before, after)
}

impl Jobs {
    pub fn new(pool: SqlitePool, lock_clock: Arc<LockClock>) -> Self {
        Self { pool, lock_clock }
    }

    /// Every job.
    pub async fn list(&self) -> Result<Vec<Job>, JobsError> {
        self.list_of(Person::Admin).await
    }

    /// The jobs of the devices a person may see. A member does not see which programs run on them.
    pub async fn list_of(&self, who: Person) -> Result<Vec<Job>, JobsError> {
        let rows: Vec<(i64, i64, String)> = sqlx::query_as(concat!(
            "SELECT id, device_id, settings FROM jobs WHERE ",
            in_scope!("device_id", "?1"),
            " ORDER BY id"
        ))
        .bind(who.member_id())
        .fetch_all(&self.pool)
        .await?;
        let mut jobs = rows.into_iter().map(job).collect::<Result<Vec<_>, _>>()?;
        if who != Person::Admin {
            for job in &mut jobs {
                job.settings.hooks = None;
            }
        }
        Ok(jobs)
    }

    /// The jobs that wait for the restore of a move, or stayed off because it was not complete.
    pub async fn held(&self, who: Person) -> Result<HashMap<i64, HeldJob>, JobsError> {
        let rows: Vec<(i64, String)> = sqlx::query_as(concat!(
            "SELECT job_id, state FROM held_jobs JOIN jobs ON jobs.id = job_id
             WHERE state <> 'restoring_off' AND ",
            in_scope!("device_id", "?1")
        ))
        .bind(who.member_id())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(job, state)| Ok((job, parse(&state)?)))
            .collect()
    }

    pub async fn create(&self, device: i64, settings: JobSettings) -> Result<Job, JobsError> {
        settings.validate()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        require_access(&mut tx, device).await?;
        check_features(&mut tx, device, &settings).await?;
        if !raise_revision(&mut tx, device).await? {
            return Err(JobsError::Unknown);
        }
        let id = insert(&mut tx, device, &settings, now_ms()).await?;
        tx.commit().await?;
        Ok(Job {
            id,
            device_id: device,
            settings,
        })
    }

    /// The kind a run gets when the agent asks for `asked`. Another one only where the job's method
    /// does not allow it: the agent may still know the job from before it had one. Refusing would
    /// cost a backup.
    pub async fn kind_of_run(
        &self,
        device: i64,
        id: i64,
        asked: BackupKind,
    ) -> Result<BackupKind, JobsError> {
        let mut connection = self.pool.acquire().await?;
        let (owner, settings) = current(&mut connection, id).await?;
        // That of another device looks like none.
        if owner != device {
            return Err(JobsError::Unknown);
        }
        // Every run of an image reads the whole source.
        if settings.image.is_some() {
            return Ok(BackupKind::Full);
        }
        let method = settings.method;
        Ok(match method.allows(asked) {
            true => asked,
            false => method.kind(),
        })
    }

    /// For whoever answers for it, not for a request: see [`Jobs::change_asked`].
    pub async fn change(&self, id: i64, settings: &JobSettings) -> Result<(), JobsError> {
        self.change_asked(id, settings, Asked::Trusted).await
    }

    /// Keeping fewer backups deletes some with the next cleaning, so it needs more than a session.
    pub async fn change_asked(
        &self,
        id: i64,
        settings: &JobSettings,
        asked: Asked<'_>,
    ) -> Result<(), JobsError> {
        settings.validate()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (device, before) = current(&mut tx, id).await?;
        if before.method != settings.method {
            return Err(JobsError::Method);
        }
        if before.image.is_some() != settings.image.is_some() {
            return Err(JobsError::Content);
        }
        // Backups of one disk do not go on with another one. Where it is may change.
        if disk_of(&before) != disk_of(settings) {
            return Err(JobsError::Content);
        }
        if settings.enabled && is_being_filled(&mut tx, id).await? {
            return Err(JobsError::RestoringFiles);
        }
        // What its backups keep can still be changed.
        if settings.enabled {
            require_access(&mut tx, device).await?;
        }
        if !is_detached(&mut tx, device).await? {
            check_features(&mut tx, device, settings).await?;
        }
        // Last, so that nobody types a password for what does not work anyway.
        let shorter = keeps_less(&before.retention, &settings.retention);
        if shorter && !asked.is_enough(&mut tx).await? {
            return Err(JobsError::Unconfirmed);
        }
        let chosen_anew = before.paths != settings.paths || before.excludes != settings.excludes;
        // Under a new plan nothing was due before now.
        let planned_anew = runs_by_itself(settings)
            && (!runs_by_itself(&before) || before.schedules != settings.schedules);
        sqlx::query(
            "UPDATE jobs SET settings = ?1, chosen_ms = iif(?2, ?4, chosen_ms),
               scheduled_ms = iif(?3, ?4, scheduled_ms)
             WHERE id = ?5",
        )
        .bind(to_json(settings)?)
        .bind(chosen_anew)
        .bind(planned_anew)
        .bind(now_ms())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        // The admin decides about it from here on.
        if settings.enabled {
            sqlx::query("DELETE FROM held_jobs WHERE job_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        for (deed, happened) in [
            (Deed::RetentionShortened, shorter),
            (Deed::JobNarrowed, holds_less(&before, settings)),
            (Deed::JobOff, before.enabled && !settings.enabled),
        ] {
            if happened {
                let about = Some(&*settings.name);
                note(&mut tx, Person::Admin, deed, about, None, now_ms()).await?;
            }
        }
        raise_revision(&mut tx, device).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether a locked backup keeps the job from being removed.
    pub async fn check_unlocked(&self, id: i64) -> Result<(), JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let locked = self.lock_clock.hold(&mut tx, Going::Job(id)).await?;
        tx.commit().await?;
        locked.map_or(Ok(()), |until| Err(JobsError::Locked { until }))
    }

    /// Takes its runs and snapshots along, none of which may be locked. Their space comes back with the next sweep.
    pub async fn remove(&self, id: i64) -> Result<(), JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(until) = self.lock_clock.hold(&mut tx, Going::Job(id)).await? {
            return Err(JobsError::Locked { until });
        }
        let restoring: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM commands JOIN runs ON runs.id = snapshot_id
             WHERE runs.job_id = ? AND result IS NULL)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if restoring {
            return Err(JobsError::Restoring);
        }
        let row: Option<(i64, Option<String>)> = sqlx::query_as(
            "DELETE FROM jobs WHERE id = ? RETURNING device_id, json_extract(settings, '$.name')",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let (device, name) = row.ok_or(JobsError::Unknown)?;
        raise_revision(&mut tx, device).await?;
        let deed = Deed::JobDeleted;
        note(
            &mut tx,
            Person::Admin,
            deed,
            name.as_deref(),
            None,
            now_ms(),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The jobs of a device when it has another revision, and its open commands without those it
    /// works on. `None` when the device is gone, or its access.
    pub async fn news(
        &self,
        commands: &Commands,
        device: i64,
        revision: i64,
        working: &[i64],
    ) -> Result<Option<(Option<AgentConfig>, Vec<Command>)>, JobsError> {
        // One transaction, so revision and jobs belong together.
        let mut tx = self.pool.begin().await?;
        let row: Option<ConfigRow> = sqlx::query_as(
            "SELECT config_revision, features, limits, wake,
                    pause_since_ms, pause_until_ms, paused_by
             FROM devices WHERE id = ? AND detached_ms IS NULL",
        )
        .bind(device)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let features = &row.features;
        let config = if row.config_revision == revision {
            None
        } else {
            let rows: Vec<(i64, i64, String)> = sqlx::query_as(
                "SELECT id, device_id, settings FROM jobs WHERE device_id = ? ORDER BY id",
            )
            .bind(device)
            .fetch_all(&mut *tx)
            .await?;
            let mut jobs = rows.into_iter().map(job).collect::<Result<Vec<_>, _>>()?;
            // Older agents would not read a job with an image, and then no poll at all.
            if !has_feature(features, FEATURE_IMAGE) {
                jobs.retain(|job| job.settings.image.is_none());
            }
            // It would take whatever disk is at the path by now.
            if !has_feature(features, FEATURE_DISKS) {
                jobs.retain(|job| disk_of(&job.settings).is_none());
            }
            if !has_feature(features, FEATURE_HOOKS) {
                jobs.retain(|job| job.settings.hooks.is_none());
            }
            // One that does not know this field still makes the backups of the schedule.
            if !has_feature(features, FEATURE_DRIVES) {
                for job in &mut jobs {
                    job.settings.on_connect = None;
                }
            }
            Some(AgentConfig {
                revision: row.config_revision,
                jobs,
                limits: limits_of(&row.limits)?,
                takes_reasons: true,
                takes_pause: true,
                takes_expected: true,
                pause: row.pause.pause(now_ms())?,
                wake: row.wake && has_feature(features, FEATURE_WAKE),
            })
        };
        let found = commands.for_device(&mut tx, device, working).await?;
        // Handing out writes with a connection of its own. Whoever holds one and waits for another
        // stops the whole server once enough devices ask at the same time.
        drop(tx);
        Ok(Some((config, commands.hand_over(found).await?)))
    }

    /// Of every device.
    pub async fn runs(&self, filter: RunFilter) -> Result<Vec<Run>, JobsError> {
        self.runs_of(Person::Admin, filter).await
    }

    /// Of the devices a person may see; one that is not among them has no runs.
    pub async fn runs_of(&self, who: Person, filter: RunFilter) -> Result<Vec<Run>, JobsError> {
        let rows: Vec<RunRow> = sqlx::query_as(concat!(
            run_columns!(),
            " WHERE (?1 IS NULL OR runs.device_id = ?1) AND (?2 IS NULL OR job_id = ?2)
               AND (?3 IS NULL OR runs.id < ?3) AND ",
            in_scope!("runs.device_id", "?5"),
            // The first is whether its backup is there and damaged.
            " AND CASE ?6
                WHEN 'trouble' THEN damaged OR (state = 'failed' AND NOT ",
            is_postponed!(),
            ") OR (has_snapshot AND state = 'warnings' AND NOT ",
            is_whole!(),
            ") WHEN 'complete' THEN has_snapshot AND NOT damaged AND ",
            is_whole!(),
            " ELSE 1 END
             ORDER BY runs.id DESC LIMIT ?4",
        ))
        .bind(filter.device)
        .bind(filter.job)
        .bind(filter.before)
        .bind(filter.limit.unwrap_or(50).clamp(1, MAX_RUNS))
        .bind(who.member_id())
        .bind(filter.result.map(name).transpose()?)
        .fetch_all(&self.pool)
        .await?;
        let run = |row: RunRow| row.run(&self.lock_clock);
        rows.into_iter().map(run).collect()
    }

    /// How the backups of the devices a person may see stand. What only the disk and the commands
    /// know is missing.
    pub async fn overview(&self, who: Person, now_ms: i64) -> Result<Overview, JobsError> {
        let mut tx = self.pool.begin().await?;
        // TOTAL instead of SUM: the numbers are the devices', and no sum of them may overflow.
        let member = who.member_id();
        let (snapshots, source_bytes): (i64, f64) = sqlx::query_as(concat!(
            "SELECT COUNT(*), TOTAL(json_extract(stats, '$.bytes'))
             FROM runs WHERE has_snapshot = 1 AND ",
            in_scope!("device_id", "?1")
        ))
        .bind(member)
        .fetch_one(&mut *tx)
        .await?;
        let running: Vec<RunRow> = sqlx::query_as(concat!(
            run_columns!(),
            " WHERE state = 'running' AND ",
            in_scope!("runs.device_id", "?1"),
            " ORDER BY runs.id"
        ))
        .bind(member)
        .fetch_all(&mut *tx)
        .await?;
        let latest: Vec<RunRow> = sqlx::query_as(concat!(
            run_columns!(),
            " WHERE runs.id IN (SELECT MAX(id) FROM runs WHERE state <> 'running' GROUP BY job_id)
              AND ",
            in_scope!("runs.device_id", "?1"),
            " ORDER BY job_id"
        ))
        .bind(member)
        .fetch_all(&mut *tx)
        .await?;
        let history: Vec<PastRow> = sqlx::query_as(concat!(
            "SELECT runs.id, job_id, kind, state, started_ms, has_snapshot, ",
            is_postponed!(),
            " AS postponed,
               CAST(COALESCE(json_extract(stats, '$.files_skipped'), 0) AS INTEGER)
                 AS files_skipped,
               has_snapshot AND runs.id IN (SELECT run_id FROM damaged_snapshots) AS damaged
             FROM jobs JOIN runs ON runs.id IN
               (SELECT id FROM runs AS own
                WHERE own.job_id = jobs.id AND own.state <> 'running' AND own.started_ms > ?1
                ORDER BY own.id DESC LIMIT ?2)
             WHERE ",
            in_scope!("jobs.device_id", "?3"),
            " ORDER BY runs.id"
        ))
        .bind(now_ms - HISTORY_DAYS as i64 * 24 * 60 * 60 * 1000)
        .bind(MAX_HISTORY)
        .bind(member)
        .fetch_all(&mut *tx)
        .await?;
        let past = |row: PastRow| {
            Ok(PastRun {
                id: row.id,
                job_id: row.job_id,
                kind: parse(&row.kind)?,
                state: parse(&row.state)?,
                started_at: row.started_ms / 1000,
                restorable: row.has_snapshot,
                files_skipped: row.files_skipped.unsigned_abs(),
                damaged: row.damaged,
                postponed: row.postponed,
            })
        };
        let run = |row: RunRow| row.run(&self.lock_clock);
        let runs = |rows: Vec<RunRow>| rows.into_iter().map(run).collect::<Result<_, _>>();
        Ok(Overview {
            snapshots: snapshots.unsigned_abs(),
            // Stops at the largest number instead of wrapping around.
            source_bytes: source_bytes as u64,
            stored_bytes: None,
            free_bytes: None,
            sweep_blocked: None,
            retention_held: false,
            waiting: Vec::new(),
            running: runs(running)?,
            latest: runs(latest)?,
            history: history
                .into_iter()
                .map(past)
                .collect::<Result<_, JobsError>>()?,
            alarms: Vec::new(),
            concerns: Vec::new(),
        })
    }

    /// The last `days` days of a clock that is `offset_minutes` ahead of UTC, today included.
    pub async fn statistics(
        &self,
        now_ms: i64,
        days: u32,
        offset_minutes: i32,
    ) -> Result<Vec<DayFigures>, JobsError> {
        let (first, offset_ms) = first_day(now_ms, days, offset_minutes);
        // TOTAL as in the overview.
        let rows: Vec<(i64, i64, i64, i64, i64, f64)> = sqlx::query_as(concat!(
            "SELECT (started_ms + ?1) / 86400000 AS day, device_id,
                    COUNT(*) FILTER (WHERE ",
            is_whole!(),
            "),
                    COUNT(*) FILTER (WHERE state = 'warnings' AND NOT ",
            is_whole!(),
            "),
                    COUNT(*) FILTER (WHERE state = 'failed' AND NOT ",
            is_postponed!(),
            "),
                    TOTAL(json_extract(stats, '$.bytes_uploaded'))
             FROM runs
             WHERE started_ms >= ?2 AND state IN ('succeeded', 'warnings', 'failed')
             GROUP BY day, device_id ORDER BY day, device_id"
        ))
        .bind(offset_ms)
        .bind(first * DAY_MS - offset_ms)
        .fetch_all(&self.pool)
        .await?;
        let figures = |(day, device_id, succeeded, warnings, failed, uploaded)| DayFigures {
            day,
            device_id,
            succeeded: i64::unsigned_abs(succeeded),
            warnings: i64::unsigned_abs(warnings),
            failed: i64::unsigned_abs(failed),
            bytes_uploaded: f64::floor(uploaded) as u64,
        };
        Ok(rows.into_iter().map(figures).collect())
    }

    /// What the store took on each of the last `days` days, and what each job has in it.
    pub async fn storage(
        &self,
        now_ms: i64,
        days: u32,
        offset_minutes: i32,
    ) -> Result<StorageFigures, JobsError> {
        let (first, offset_ms) = first_day(now_ms, days, offset_minutes);
        let since = first * DAY_MS - offset_ms;
        // With a single MAX() SQLite takes the other columns from the row that has it.
        let days: Vec<(i64, i64, Option<i64>, i64)> = sqlx::query_as(
            "SELECT (measured_ms + ?1) / 86400000 AS day, stored_bytes, free_bytes, MAX(measured_ms)
             FROM storage_samples WHERE measured_ms >= ?2 GROUP BY day ORDER BY day",
        )
        .bind(offset_ms)
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        // TOTAL as in the overview.
        let jobs: Vec<(i64, i64, i64, f64, f64)> = sqlx::query_as(
            "SELECT jobs.id, jobs.device_id,
                    (SELECT COUNT(*) FROM runs WHERE job_id = jobs.id AND has_snapshot = 1),
                    (SELECT TOTAL(json_extract(stats, '$.bytes')) FROM runs WHERE id =
                      (SELECT MAX(id) FROM runs WHERE job_id = jobs.id AND has_snapshot = 1))
                      AS latest,
                    (SELECT TOTAL(json_extract(stats, '$.bytes_uploaded')) FROM runs
                     WHERE job_id = jobs.id AND started_ms >= ? AND state <> 'running')
             FROM jobs ORDER BY latest DESC, jobs.id",
        )
        .bind(since)
        .fetch_all(&self.pool)
        .await?;
        Ok(StorageFigures {
            days: days
                .into_iter()
                .map(|(day, stored, free, _)| StorageDay {
                    day,
                    stored_bytes: stored.unsigned_abs(),
                    free_bytes: free.map(i64::unsigned_abs),
                })
                .collect(),
            jobs: jobs
                .into_iter()
                .map(
                    |(job_id, device_id, snapshots, latest, uploaded)| JobStorage {
                        job_id,
                        device_id,
                        snapshots: snapshots.unsigned_abs(),
                        latest_bytes: latest as u64,
                        bytes_uploaded: uploaded as u64,
                    },
                )
                .collect(),
        })
    }

    /// The newest backup of a job of files.
    pub async fn newest_files(&self, id: i64) -> Result<i64, JobsError> {
        let mut connection = self.pool.acquire().await?;
        if current(&mut connection, id).await?.1.image.is_some() {
            return Err(JobsError::Content);
        }
        newest(&mut connection, id)
            .await?
            .ok_or(JobsError::NoBackup)
    }

    pub async fn run(&self, id: i64) -> Result<Run, JobsError> {
        self.run_of(Person::Admin, id).await
    }

    /// One of a device the person may see.
    pub async fn run_of(&self, who: Person, id: i64) -> Result<Run, JobsError> {
        let filter = RunFilter {
            before: Some(id.saturating_add(1)),
            limit: Some(1),
            ..RunFilter::default()
        };
        let newest = self.runs_of(who, filter).await?.pop();
        newest.filter(|run| run.id == id).ok_or(JobsError::Unknown)
    }

    /// What a run of this job said about itself, as a person may read it: which programs run around
    /// a backup is the admin's affair.
    pub async fn told(
        &self,
        who: Person,
        job: i64,
        mut report: Report,
    ) -> Result<Report, JobsError> {
        if who == Person::Admin {
            return Ok(report);
        }
        let mut connection = self.pool.acquire().await?;
        let hooks = current(&mut connection, job).await?.1.hooks;
        let programs: Vec<String> = hooks
            .into_iter()
            .flat_map(|hooks| [hooks.before, hooks.after])
            .flatten()
            .collect();
        hide_programs(&mut report, &programs);
        Ok(report)
    }
}

/// Instead of what an agent said about a program.
const HIDDEN_PROGRAM: &str = "a program around the backup did not run as it should";

/// Takes out of a report whatever is about programs around a backup. An older agent gives no
/// reason; then the name of one tells.
fn hide_programs(report: &mut Report, programs: &[String]) {
    let names_one = |text: &str| {
        programs
            .iter()
            .any(|program| text.contains(program.as_str()))
    };
    let is_about_one =
        |reason: Option<&Reason>| reason.is_some_and(|reason| reason::is_about_hooks(&reason.code));
    let hide = |reason: &mut Option<Reason>| {
        let Some(reason) = reason else { return };
        // The exit code names nothing.
        let exits = [reason::HOOK_BEFORE_EXIT, reason::HOOK_AFTER_EXIT];
        if !exits.contains(&reason.code.as_str()) {
            reason.detail = None;
        }
    };
    let message = report.message.as_deref().unwrap_or_default();
    if is_about_one(report.reason.as_ref()) || names_one(message) {
        report.message = Some(HIDDEN_PROGRAM.to_owned());
        hide(&mut report.reason);
    }
    for warning in &mut report.warnings {
        let named = names_one(&warning.message) || names_one(&warning.path);
        if is_about_one(warning.reason.as_ref()) || named {
            warning.path.clear();
            warning.message = HIDDEN_PROGRAM.to_owned();
            hide(&mut warning.reason);
        }
    }
}

/// The first of the last `days` days of a clock that is `offset_minutes` ahead of UTC, and that
/// offset in milliseconds.
fn first_day(now_ms: i64, days: u32, offset_minutes: i32) -> (i64, i64) {
    // No clock on earth is further from UTC.
    let offset_ms = i64::from(offset_minutes.clamp(-14 * 60, 14 * 60)) * 60 * 1000;
    let today = (now_ms + offset_ms).div_euclid(DAY_MS);
    let first = today + 1 - i64::from(days.clamp(1, MAX_STATISTICS_DAYS));
    (first, offset_ms)
}

/// The device of a job and how it is set.
pub async fn current(
    tx: &mut sqlx::SqliteConnection,
    job: i64,
) -> Result<(i64, JobSettings), JobsError> {
    let row: Option<(i64, String)> =
        sqlx::query_as("SELECT device_id, settings FROM jobs WHERE id = ?")
            .bind(job)
            .fetch_optional(tx)
            .await?;
    let (device, settings) = row.ok_or(JobsError::Unknown)?;
    Ok((device, from_json(&settings)?))
}

/// Whether the schedule starts backups of the job.
pub fn runs_by_itself(settings: &JobSettings) -> bool {
    settings.enabled && !settings.schedules.is_empty()
}

/// Writes a new job; the caller raises the revision of its device.
pub async fn insert(
    tx: &mut sqlx::SqliteConnection,
    device: i64,
    settings: &JobSettings,
    now_ms: i64,
) -> Result<i64, JobsError> {
    let row = sqlx::query(
        "INSERT INTO jobs (device_id, settings, chosen_ms, scheduled_ms) VALUES (?1, ?2, ?3, ?3)",
    )
    .bind(device)
    .bind(to_json(settings)?)
    .bind(now_ms)
    .execute(tx)
    .await?;
    Ok(row.last_insert_rowid())
}

/// Fails when the access of a device was taken away: it hears of nothing any more.
pub async fn require_access(tx: &mut sqlx::SqliteConnection, device: i64) -> Result<(), JobsError> {
    match is_detached(tx, device).await? {
        true => Err(JobsError::Detached),
        false => Ok(()),
    }
}

/// Turns a job on, but for a device without access. Nothing was due before now.
pub async fn switch_on(
    tx: &mut sqlx::SqliteConnection,
    job: i64,
    now_ms: i64,
) -> Result<(), JobsError> {
    let (device, mut settings) = current(tx, job).await?;
    if is_detached(tx, device).await? {
        return Ok(());
    }
    settings.enabled = true;
    sqlx::query("UPDATE jobs SET settings = ?, scheduled_ms = ? WHERE id = ?")
        .bind(to_json(&settings)?)
        .bind(now_ms)
        .bind(job)
        .execute(&mut *tx)
        .await?;
    raise_revision(tx, device).await?;
    Ok(())
}

/// Whether the restore a job was moved with still goes on. A backup of half a folder looks as if the
/// rest was deleted, and pushes the good ones out.
pub async fn is_being_filled(
    connection: &mut sqlx::SqliteConnection,
    job: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM held_jobs
                        WHERE job_id = ? AND state IN ('restoring', 'restoring_off'))",
    )
    .bind(job)
    .fetch_one(connection)
    .await
}

/// The one disk a job is about, by what the disk itself says.
pub(crate) fn disk_of(settings: &JobSettings) -> Option<&DiskId> {
    settings.image.as_ref()?.disk.as_ref()
}

/// An agent that does not know images or programs around a backup could not read the job, and one
/// that does not know drives would never begin it.
pub async fn check_features(
    tx: &mut sqlx::SqliteConnection,
    device: i64,
    settings: &JobSettings,
) -> Result<(), JobsError> {
    let features: Option<String> = sqlx::query_scalar("SELECT features FROM devices WHERE id = ?")
        .bind(device)
        .fetch_optional(tx)
        .await?;
    let features = features.ok_or(JobsError::Unknown)?;
    let needs = [
        (settings.image.is_some(), FEATURE_IMAGE),
        (disk_of(settings).is_some(), FEATURE_DISKS),
        (settings.hooks.is_some(), FEATURE_HOOKS),
        (settings.on_connect.is_some(), FEATURE_DRIVES),
    ];
    needs
        .iter()
        .all(|(needed, feature)| !needed || has_feature(&features, feature))
        .then_some(())
        .ok_or(JobsError::Unsupported)
}

/// `false` when there is no such device.
pub async fn raise_revision(
    tx: &mut sqlx::SqliteConnection,
    device: i64,
) -> Result<bool, sqlx::Error> {
    let changed =
        sqlx::query("UPDATE devices SET config_revision = config_revision + 1 WHERE id = ?")
            .bind(device)
            .execute(tx)
            .await?
            .rows_affected();
    Ok(changed == 1)
}

fn job((id, device_id, settings): (i64, i64, String)) -> Result<Job, JobsError> {
    Ok(Job {
        id,
        device_id,
        settings: from_json(&settings)?,
    })
}

/// What a running backup will be about: an image has its size from the start, anything else is
/// about as large as the backup before. [`crate::app::App::live`] knows better.
fn expected(
    state: &str,
    stats: &str,
    earlier: Option<&str>,
    image: bool,
    started_ms: i64,
) -> Result<Option<Expected>, JobsError> {
    if state != "running" {
        return Ok(None);
    }
    let read = |text: &str| -> Result<RunStats, JobsError> {
        match text {
            "{}" => Ok(RunStats::default()),
            text => Ok(from_json(text)?),
        }
    };
    let own = read(stats)?;
    let stats = match earlier {
        _ if image && own.bytes > 0 => own,
        Some(earlier) => read(earlier)?,
        None => return Ok(None),
    };
    Ok(Some(Expected {
        files: stats.files,
        bytes: stats.bytes,
        heard_ms: started_ms,
    }))
}

impl RunRow {
    fn run(self, lock_clock: &LockClock) -> Result<Run, JobsError> {
        Ok(Run {
            locked_until: lock_clock.until(self.locked_until_ms),
            id: self.id,
            job_id: self.job_id,
            job_name: self.job_name,
            device_id: self.device_id,
            device_name: self.device_name,
            kind: parse(&self.kind)?,
            trigger: match (self.local, self.connected) {
                (true, _) => Trigger::Local,
                (_, true) => Trigger::Connected,
                _ => parse(&self.started_by)?,
            },
            state: parse(&self.state)?,
            started_at: self.started_ms / 1000,
            finished_at: self.finished_ms.map(|ms| ms / 1000),
            stats: match self.stats.as_str() {
                "{}" => Default::default(),
                text => from_json(text)?,
            },
            current_path: None,
            expected: expected(
                &self.state,
                &self.stats,
                self.earlier_stats.as_deref(),
                self.image,
                self.started_ms,
            )?,
            held: self.held,
            postponed: self.postponed,
            message: None,
            restorable: self.has_snapshot,
            image: self.image,
            damaged: self.damaged,
            // A backup that is gone keeps nothing.
            kept: self.kept.filter(|_| self.has_snapshot),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_wait_goes_around_the_week() {
        let wait = |days: &[u8], minutes: &[u16]| {
            let schedule = |minute: &u16| Schedule {
                kind: BackupKind::Full,
                weekdays: days.to_vec(),
                minute: *minute,
            };
            let schedules: Vec<Schedule> = minutes.iter().map(schedule).collect();
            longest_wait_ms(&schedules).map(|wait| wait / (60 * 60 * 1000))
        };
        let daily = [0, 1, 2, 3, 4, 5, 6];
        assert_eq!(wait(&daily, &[]), None);
        assert_eq!(wait(&daily, &[60]), Some(24));
        assert_eq!(wait(&daily, &[60, 780]), Some(12));
        assert_eq!(wait(&[0, 1, 2, 3, 4], &[60]), Some(3 * 24));
        assert_eq!(wait(&[3], &[60]), Some(7 * 24));
        // Many on one day save little of the others.
        assert_eq!(wait(&[3], &[60, 120, 180, 240]), Some(7 * 24 - 3));
    }
}
