//! Trials: a device restores a few files into a folder of its own and compares them, so that a job is
//! known to restore before anybody needs it (ADR 0007).

use hangar_backup_protocol::admin::CommandStatus;
use hangar_backup_protocol::agent::{Action, CommandResult, FEATURE_TRIAL};
use hangar_backup_protocol::ease::{
    TrialResult, TrialSettings, TrialStatus, MAX_TRIAL_BYTES, MAX_TRIAL_CANDIDATES,
};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::{reason, Reason};
use sqlx::SqliteConnection;

use super::proofs::Shown;
use super::{Commands, Part};
use crate::activity::note;
use crate::clock::now_ms;
use crate::devices::{has_feature, is_paused, ONLINE_MS};
use crate::jobs::{current, JobsError};
use crate::names::{parse, to_json};
use crate::person::Person;
use crate::restores::RestoreError;
use crate::store::{Store, StoreError};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Trials ordered by the server lie at least so far apart, unless there are too many jobs for that.
const LARGEST_GAP_MS: i64 = 60 * 60 * 1000;
/// Trials that devices are at. An older one waits for a device that has gone and counts no more.
const MAX_OPEN: i64 = 2;
const OPEN_COUNTS_MS: i64 = 60 * 60 * 1000;
/// Together of the files drawn: enough for some to spare when a few have changed since.
const DRAWN_BYTES: u64 = 3 * MAX_TRIAL_BYTES;
/// Of a job that backs up when its drive comes, the files are there only for a while.
const DRIVE_STAYS_MS: i64 = 3 * 60 * 60 * 1000;
/// On so many days it could not be tried before the admin is told.
pub(crate) const UNTRIED_IS_WRONG: i64 = 3;
/// Days on which it could not be tried are forgotten when no other came for so long, or for two
/// periods. A good trial in between does not make up for them: a device that answers only now and
/// then, or a stolen key that answers in its place, would never be noticed.
const UNTRIED_COUNTS_MS: i64 = 30 * DAY_MS;
/// The largest whole number a browser reads exactly.
const MAX_BYTES: u64 = 1 << 53;

impl Commands {
    pub async fn trials(&self) -> Result<TrialStatus, JobsError> {
        let rows: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT job_id, sealed FROM trials ORDER BY job_id")
                .fetch_all(&self.pool)
                .await?;
        let jobs = rows
            .into_iter()
            .map(|(job, sealed)| self.unlock(Part::Trial, job, &sealed));
        Ok(TrialStatus {
            settings: TrialSettings {
                every_days: self.trial_days().await?,
            },
            jobs: jobs.collect::<Result<_, _>>()?,
        })
    }

    async fn trial_days(&self) -> Result<Option<u16>, JobsError> {
        Ok(sqlx::query_scalar("SELECT every_days FROM trial_state")
            .fetch_one(&self.pool)
            .await?)
    }

    pub async fn save_trials(&self, settings: TrialSettings) -> Result<(), JobsError> {
        if settings
            .every_days
            .is_some_and(|days| !(1..=365).contains(&days))
        {
            return Err(JobsError::TrialDays);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed =
            sqlx::query("UPDATE trial_state SET every_days = ?1 WHERE every_days IS NOT ?1")
                .bind(settings.every_days)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        if changed > 0 {
            let deed = match settings.every_days {
                None => Deed::TrialsOff,
                Some(_) => Deed::TrialsChanged,
            };
            note(&mut tx, Person::Admin, deed, None, None, now_ms()).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Orders a trial of the job's newest backup. One that is still open counts for this one.
    pub async fn order_trial(
        &self,
        store: &Store,
        job: i64,
        now_ms: i64,
    ) -> Result<CommandStatus, RestoreError> {
        let mut connection = self.pool.acquire().await.map_err(JobsError::from)?;
        let (device, settings) = current(&mut connection, job).await?;
        if settings.image.is_some() {
            return Err(JobsError::Content.into());
        }
        let snapshot = newest(&mut connection, job).await?;
        drop(connection);
        let snapshot = snapshot.ok_or(JobsError::NoBackup)?;
        let paths = match store
            .sample(snapshot, MAX_TRIAL_CANDIDATES, DRAWN_BYTES)
            .await
        {
            // Deleted in this moment.
            Err(StoreError::NoSnapshot(_)) => return Err(JobsError::NoBackup.into()),
            paths => paths?,
        };
        Ok(self
            .order_sample(device, job, snapshot, paths, now_ms)
            .await?)
    }

    async fn order_sample(
        &self,
        device: i64,
        job: i64,
        snapshot: i64,
        paths: Vec<String>,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        if paths.is_empty() {
            return Err(JobsError::NoBackup);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT platform, features FROM devices JOIN jobs ON device_id = devices.id
             WHERE jobs.id = ?",
        )
        .bind(job)
        .fetch_optional(&mut *tx)
        .await?;
        let (platform, features) = row.ok_or(JobsError::Unknown)?;
        if !has_feature(&features, FEATURE_TRIAL) {
            return Err(JobsError::Unsupported);
        }
        if is_paused(&mut tx, device, now_ms).await? {
            return Err(JobsError::Paused);
        }
        let open: Option<i64> = sqlx::query_scalar(
            "SELECT commands.id FROM commands JOIN runs ON runs.id = snapshot_id
             WHERE trial = 1 AND result IS NULL AND job_id = ? LIMIT 1",
        )
        .bind(job)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = open {
            return Ok(CommandStatus { id, result: None });
        }
        // From here on nobody deletes it: the open command holds it.
        let there: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ? AND has_snapshot = 1)",
        )
        .bind(snapshot)
        .fetch_one(&mut *tx)
        .await?;
        if !there {
            return Err(JobsError::NoBackup);
        }
        let action = Action::TryRestore {
            snapshot_id: snapshot,
            paths,
            platform: parse(&platform)?,
        };
        let status = self
            .order(&mut tx, Person::Admin, device, &action, now_ms)
            .await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Orders the trial that is due most, if there is one: one at a time and with time in between, so
    /// that the devices do not all restore at once. `true` when a device has something to do.
    pub async fn try_next(&self, store: &Store, now_ms: i64) -> Result<bool, RestoreError> {
        let Some((device, job)) = self.trial_due(now_ms).await? else {
            return Ok(false);
        };
        let mut connection = self.pool.acquire().await.map_err(JobsError::from)?;
        let snapshot = newest(&mut connection, job).await?;
        drop(connection);
        let Some(snapshot) = snapshot else {
            return Ok(false);
        };
        let result = TrialResult {
            job_id: job,
            snapshot_id: snapshot,
            finished_at: now_ms / 1000,
            files: 0,
            bytes: 0,
            failed: 0,
            message: None,
            reason: None,
        };
        match store
            .sample(snapshot, MAX_TRIAL_CANDIDATES, DRAWN_BYTES)
            .await
        {
            // A backup of empty folders is no trouble, there is only nothing to compare.
            Ok(paths) if paths.is_empty() => {
                self.note_trial(&result, now_ms).await?;
                Ok(false)
            }
            Ok(paths) => {
                let ordered = self.order_sample(device, job, snapshot, paths, now_ms);
                match ordered.await {
                    Ok(_) => Ok(true),
                    // Changed in this moment; the next round looks again.
                    Err(
                        JobsError::Unknown
                        | JobsError::NoBackup
                        | JobsError::Unsupported
                        | JobsError::Paused,
                    ) => Ok(false),
                    Err(error) => Err(error.into()),
                }
            }
            Err(StoreError::NoSnapshot(_)) => Ok(false),
            // What cannot be listed cannot be restored.
            Err(error) if error.is_damage() => {
                eprintln!("error: trying out a restore: {error}");
                let message = "a part of the file list is damaged or missing on the server";
                let result = TrialResult {
                    failed: 1,
                    message: Some(message.to_owned()),
                    reason: Some(Reason {
                        code: reason::BACKUP_DAMAGED.to_owned(),
                        detail: None,
                    }),
                    ..result
                };
                self.note_trial(&result, now_ms).await?;
                Ok(false)
            }
            Err(error @ (StoreError::Database(_) | StoreError::Stopping)) => Err(error.into()),
            // It is looked at again tomorrow. Without a note this job would stay the next one, and
            // no other would ever be tried.
            Err(error) => {
                eprintln!("error: trying out a restore: {error}");
                let message = match error {
                    StoreError::NothingToTry => {
                        "no file with content that can be tried was found in the part of the list that was looked at"
                    }
                    _ => "the server could not read the file list of the backup",
                };
                let result = TrialResult {
                    message: Some(message.to_owned()),
                    reason: Some(Reason {
                        code: reason::TRIAL_NOT_POSSIBLE.to_owned(),
                        detail: Some(message.to_owned()),
                    }),
                    ..result
                };
                self.note_trial(&result, now_ms).await?;
                Ok(false)
            }
        }
    }

    /// The device and the job whose turn it is: the one that waits longest, of those whose device is
    /// there, able and idle.
    async fn trial_due(&self, now_ms: i64) -> Result<Option<(i64, i64)>, JobsError> {
        let Some(days) = self.trial_days().await? else {
            return Ok(None);
        };
        let period_ms = i64::from(days) * DAY_MS;
        let (jobs, last_ms, open): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM jobs),
               MAX(COALESCE((SELECT MAX(created_ms) FROM commands WHERE trial = 1), 0),
                   COALESCE((SELECT MAX(finished_ms) FROM trials), 0)),
               (SELECT COUNT(*) FROM commands
                WHERE trial = 1 AND result IS NULL AND created_ms > ?)",
        )
        .bind(now_ms - OPEN_COUNTS_MS)
        .fetch_one(&self.pool)
        .await?;
        let gap_ms = LARGEST_GAP_MS.min(period_ms / jobs.max(1) / 2);
        // A clock that was set back must not hold it up.
        if open >= MAX_OPEN || (last_ms..last_ms.saturating_add(gap_ms)).contains(&now_ms) {
            return Ok(None);
        }
        // One that was withdrawn, never answered or could not be made is ordered again the next day.
        let due: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT devices.id, jobs.id, features
             FROM jobs JOIN devices ON devices.id = device_id
               LEFT JOIN trials ON trials.job_id = jobs.id
             WHERE last_seen_ms > ?1
               AND (pause_since_ms IS NULL OR pause_until_ms <= ?3)
               AND json_type(settings, '$.image') IS NULL
               AND (finished_ms IS NULL OR finished_ms > ?3
                    OR finished_ms <= IIF(outcome = 'untried', MAX(?2, ?4), ?2))
               AND EXISTS (SELECT 1 FROM runs WHERE job_id = jobs.id AND has_snapshot = 1)
               AND (json_type(settings, '$.on_connect') IS NULL
                    OR EXISTS (SELECT 1 FROM runs WHERE job_id = jobs.id AND has_snapshot = 1
                                 AND finished_ms > ?5))
               AND NOT EXISTS (SELECT 1 FROM runs
                               WHERE device_id = devices.id AND state = 'running')
               AND NOT EXISTS (SELECT 1 FROM commands
                               WHERE device_id = devices.id AND result IS NULL)
               AND NOT EXISTS (SELECT 1 FROM commands JOIN runs ON runs.id = snapshot_id
                               WHERE runs.job_id = jobs.id AND trial = 1
                                 AND created_ms > ?4 AND created_ms <= ?3)
             ORDER BY COALESCE(finished_ms, 0), jobs.id",
        )
        .bind(now_ms - ONLINE_MS)
        .bind(now_ms - period_ms)
        .bind(now_ms)
        .bind(now_ms - DAY_MS)
        .bind(now_ms - DRIVE_STAYS_MS)
        .fetch_all(&self.pool)
        .await?;
        Ok(due
            .into_iter()
            .find(|(_, _, features)| has_feature(features, FEATURE_TRIAL))
            .map(|(device, job, _)| (device, job)))
    }

    /// Ends the open trials of these backups. A trial is only a check, so it does not keep the admin
    /// from deleting what it reads.
    pub async fn withdraw_trials(&self, snapshots: &[i64], now_ms: i64) -> Result<(), JobsError> {
        let open: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM commands WHERE trial = 1 AND result IS NULL
               AND snapshot_id IN (SELECT value FROM json_each(?))",
        )
        .bind(to_json(&snapshots)?)
        .fetch_all(&self.pool)
        .await?;
        self.withdraw_all(&open, now_ms).await
    }

    pub async fn withdraw_trials_of(&self, job: i64, now_ms: i64) -> Result<(), JobsError> {
        let open: Vec<i64> = sqlx::query_scalar(
            "SELECT commands.id FROM commands JOIN runs ON runs.id = snapshot_id
             WHERE trial = 1 AND result IS NULL AND job_id = ?",
        )
        .bind(job)
        .fetch_all(&self.pool)
        .await?;
        self.withdraw_all(&open, now_ms).await
    }

    async fn withdraw_all(&self, open: &[i64], now_ms: i64) -> Result<(), JobsError> {
        for &id in open {
            self.close(id, &CommandResult::Cancelled, now_ms).await?;
        }
        Ok(())
    }

    async fn note_trial(&self, result: &TrialResult, now_ms: i64) -> Result<(), JobsError> {
        let mut connection = self.pool.acquire().await?;
        self.keep_trial(&mut connection, result, now_ms).await
    }

    async fn keep_trial(
        &self,
        connection: &mut SqliteConnection,
        result: &TrialResult,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let outcome = match (result.failed, &result.message) {
            (0, None) => "good",
            (0, Some(_)) => "untried",
            _ => "wrong",
        };
        let before: Option<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
            "SELECT untried_times, counted_ms, (SELECT every_days FROM trial_state)
             FROM trials WHERE job_id = ?",
        )
        .bind(result.job_id)
        .fetch_optional(&mut *connection)
        .await?;
        let before = before.and_then(|(times, counted_ms, days)| {
            let counts_ms = UNTRIED_COUNTS_MS.max(2 * DAY_MS * days.unwrap_or(0));
            let counts = counted_ms.is_some_and(|at| now_ms.saturating_sub(at) <= counts_ms);
            counts.then_some((times, counted_ms))
        });
        let (times, counted_ms) = match (outcome, before) {
            // Not enough of them yet to tell anybody; once told, a good one ends it.
            ("good", Some((times, counted_ms))) if times < UNTRIED_IS_WRONG => (times, counted_ms),
            // Trying three times by hand in an hour is not three days without a trial.
            ("untried", Some((times, Some(counted_ms))))
                if (counted_ms..counted_ms.saturating_add(DAY_MS)).contains(&now_ms) =>
            {
                (times, Some(counted_ms))
            }
            ("untried", before) => (before.map_or(0, |(times, _)| times) + 1, Some(now_ms)),
            _ => (0, None),
        };
        // Its job may have been deleted.
        sqlx::query(
            "INSERT OR REPLACE INTO trials
               (job_id, outcome, untried_times, counted_ms, finished_ms, sealed)
             SELECT id, ?2, ?3, ?4, ?5, ?6 FROM jobs WHERE id = ?1",
        )
        .bind(result.job_id)
        .bind(outcome)
        .bind(times)
        .bind(counted_ms)
        .bind(now_ms)
        .bind(self.lock(Part::Trial, result.job_id, result)?)
        .execute(connection)
        .await?;
        Ok(())
    }

    /// Keeps what a device says about a trial, or that it said nothing. The numbers are the device's, so
    /// what it does not name counts as not restored. Which files there were, and whether the server
    /// itself could read them, is known here: a device that has shown none has tried none.
    pub(super) async fn trial_answered(
        &self,
        tx: &mut SqliteConnection,
        snapshot: i64,
        shown: Shown,
        result: &CommandResult,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let asked = shown.proven;
        let (files, bytes, failed, message, reason) = match result {
            CommandResult::Restored { .. } | CommandResult::Failed { .. } if shown.damaged > 0 => {
                let message = "a part of the backup is damaged or missing on the server";
                let reason = Reason {
                    code: reason::BACKUP_DAMAGED.to_owned(),
                    detail: None,
                };
                (0, 0, shown.damaged, Some(message.into()), Some(reason))
            }
            CommandResult::Restored { .. } if asked == 0 => {
                let message = "none of the files is at the device any more as it was backed up";
                let reason = Reason {
                    code: reason::TRIAL_UNPROVEN.to_owned(),
                    detail: None,
                };
                (0, 0, 0, Some(message.into()), Some(reason))
            }
            CommandResult::Restored {
                files,
                bytes,
                failed,
                ..
            } => {
                let failed = (*failed).clamp(asked.saturating_sub(*files), asked);
                (asked - failed, (*bytes).min(MAX_BYTES), failed, None, None)
            }
            // It could not try, which is no word about the backup.
            CommandResult::Failed {
                message, reason, ..
            } => (0, 0, 0, Some(message.clone()), reason.clone()),
            CommandResult::Done
            | CommandResult::Browsed { .. }
            | CommandResult::Folders { .. }
            | CommandResult::Disks { .. }
            | CommandResult::Measured { .. }
            | CommandResult::Covered { .. }
            | CommandResult::Cancelled => return Ok(()),
        };
        let job: Option<i64> = sqlx::query_scalar("SELECT job_id FROM runs WHERE id = ?")
            .bind(snapshot)
            .fetch_optional(&mut *tx)
            .await?;
        let Some(job_id) = job else {
            return Ok(());
        };
        let result = TrialResult {
            job_id,
            snapshot_id: snapshot,
            finished_at: now_ms / 1000,
            files,
            bytes,
            failed,
            message,
            reason,
        };
        self.keep_trial(tx, &result, now_ms).await
    }
}

/// The newest backup of a job.
pub(crate) async fn newest(
    connection: &mut SqliteConnection,
    job: i64,
) -> Result<Option<i64>, JobsError> {
    Ok(
        sqlx::query_scalar("SELECT MAX(id) FROM runs WHERE job_id = ? AND has_snapshot = 1")
            .bind(job)
            .fetch_one(connection)
            .await?,
    )
}
