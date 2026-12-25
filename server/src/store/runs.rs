//! The rows of runs, their pages and the chunks a device knows.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use hangar_backup_protocol::agent::{FinishRun, Platform};
use hangar_backup_protocol::{
    reason, BackupKind, JobSettings, Reason, RunState, RunStats, Schedule, Trigger,
};
use serde::{Deserialize, Serialize};

use sqlx::SqliteConnection;

use super::db::Db;
use super::manifest::{self, Manifests};
use super::objects::ObjectName;
use super::report::Report;
use super::{blocking, Going, LockClock, StoreError};
use crate::clock::now_ms;
use crate::devices::is_paused;
use crate::jobs::is_being_filled;
use crate::names::{from_json, name, parse, to_json};

/// Runs one device may start within an hour, and so many more for each of its jobs. More than one a
/// minute, which any program at the device may order, and the retries over a bad line; less than what
/// fills the history of a device.
const MAX_RUNS_AN_HOUR: i64 = 120;
const MAX_RUNS_AN_HOUR_PER_JOB: i64 = 10;
const HOUR_MS: i64 = 60 * 60 * 1000;

/// A page in use with a run that uses it.
pub struct PageInUse {
    pub device: i64,
    pub run: i64,
    /// Of a snapshot, or of a run that may become one. The others broke off, or were deleted while a
    /// running one builds upon them.
    pub is_needed: bool,
    /// Of a snapshot.
    pub is_backup: bool,
    pub object: ObjectName,
}

/// Who starts a run for what.
#[derive(Debug, Clone, Copy)]
pub struct NewRun {
    pub device: i64,
    pub job: i64,
    pub kind: BackupKind,
    pub trigger: Trigger,
}

/// A chunk that a measurement counted with the backups of a device, and the run it counted for.
#[derive(Debug, Clone, Copy)]
pub struct Counted {
    pub chunk: u128,
    pub run: i64,
    pub bytes: u64,
}

/// Whether the measured use of a device in `devices` still counts: all backups it had then are there.
/// Newer ones only add to it.
macro_rules! use_holds {
    () => {
        "(used_of IS (SELECT COUNT(*) || '/' || COALESCE(SUM(id), 0) FROM runs
                      WHERE runs.device_id = devices.id AND has_snapshot = 1
                        AND id <= used_until))"
    };
}
pub(crate) use use_holds;

/// Why a run failed without anything being wrong with the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedFor {
    /// It waited too long for the end of a pause.
    Paused,
    /// The backups of the device need more than its limit: it never began, or the server ended it
    /// ([`GivenUp::Quota`]).
    Quota,
}

/// A run as it was registered.
#[derive(Debug)]
pub struct Registered {
    pub run: i64,
    /// Full when there is nothing to compare with.
    pub kind: BackupKind,
    pub baseline: Option<i64>,
    pub resumes: Option<i64>,
    /// The paths of the job, which the file list has to keep to.
    pub paths: Vec<String>,
    pub platform: Platform,
    /// The job backs up an image: its pages are block lists, and it always reads everything.
    pub image: bool,
}

/// A run and the device it belongs to: no device touches the runs of another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RunOf {
    pub device: i64,
    pub run: i64,
}

/// What the server itself found out about the end of a run.
pub struct Ending<'a> {
    pub report: Option<&'a ObjectName>,
    /// A folder of the job is not there.
    pub lacks_path: bool,
    /// The device kept to a pause.
    pub paused: bool,
}

/// Why the server ended a run its device did not end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GivenUp {
    Silent,
    ServerStopped,
    AgentStopped,
    /// It gave signs of life, but no data for hours.
    Stalled,
    /// It went beyond the limit of its device.
    Quota,
}

impl GivenUp {
    pub(super) fn report(self) -> Report {
        let (code, message) = match self {
            Self::Silent => (
                reason::SILENT,
                "nothing came from the device for ten minutes",
            ),
            Self::ServerStopped => (
                reason::SERVER_STOPPED,
                "the server stopped in the middle of the backup",
            ),
            Self::AgentStopped => (
                reason::AGENT_STOPPED,
                "the agent or the computer stopped in the middle of the backup",
            ),
            Self::Stalled => (
                reason::STALLED,
                "the device sent nothing of its files for six hours, so the server ended the backup",
            ),
            Self::Quota => (
                reason::QUOTA_REACHED,
                "the backup needs more than the limit of the computer, so the server ended it",
            ),
        };
        said(code, message)
    }
}

/// What the server says about a run its device said nothing about.
fn said(code: &str, message: &str) -> Report {
    Report {
        warnings: Vec::new(),
        message: Some(message.to_owned()),
        reason: Some(Reason {
            code: code.to_owned(),
            detail: None,
        }),
    }
}

impl Db {
    /// A run of the same job that is still running has died: the device has one agent, and that
    /// agent starts anew, after a crash or because the answer to its first try got lost.
    pub async fn insert_run(
        &self,
        new: NewRun,
        after: Option<i64>,
    ) -> Result<Registered, StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        // Its request may have been let in a moment before.
        if is_detached(&mut tx, new.device).await? {
            return Err(StoreError::NoJob(new.job));
        }
        if is_being_filled(&mut tx, new.job).await? {
            return Err(StoreError::RestoringFiles);
        }
        let too_many: bool = sqlx::query_scalar(
            "SELECT (SELECT COUNT(*) FROM runs WHERE device_id = ?1 AND started_ms > ?2)
                    >= ?3 + ?4 * (SELECT COUNT(*) FROM jobs WHERE device_id = ?1)",
        )
        .bind(new.device)
        .bind(now_ms() - HOUR_MS)
        .bind(MAX_RUNS_AN_HOUR)
        .bind(MAX_RUNS_AN_HOUR_PER_JOB)
        .fetch_one(&mut *tx)
        .await?;
        if too_many {
            return Err(StoreError::TooManyRuns);
        }
        let dead: Vec<i64> = sqlx::query_scalar(
            "UPDATE runs SET state = iif(cancel, 'cancelled', 'failed'), finished_ms = ?,
               ended_by = iif(cancel, NULL, ?)
             WHERE state = 'running' AND job_id = ? AND device_id = ? RETURNING id",
        )
        .bind(now_ms())
        .bind(name(GivenUp::AgentStopped)?)
        .bind(new.job)
        .bind(new.device)
        .fetch_all(&mut *tx)
        .await?;
        forget_cancelled(&mut tx, &dead).await?;
        let first_try: Option<i64> = sqlx::query_scalar(
            "SELECT COALESCE(first_try, id) FROM runs
             WHERE id = ? AND job_id = ? AND device_id = ?",
        )
        .bind(after)
        .bind(new.job)
        .bind(new.device)
        .fetch_optional(&mut *tx)
        .await?;
        // Who wanted a run to end does not want the next try either. Any try counts: the device
        // knows nothing of one when the answer to its start got lost.
        let cancelled: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs
                            WHERE job_id = ? AND cancel = 1 AND ? IN (id, first_try))",
        )
        .bind(new.job)
        .bind(first_try)
        .fetch_one(&mut *tx)
        .await?;
        if cancelled {
            tx.commit().await?;
            return Err(StoreError::Cancelled);
        }
        // No failed run is left: the device makes the backup after the pause.
        if is_paused(&mut tx, new.device, now_ms()).await? {
            tx.commit().await?;
            return Err(StoreError::Paused);
        }
        if is_over_quota(&mut tx, new.device).await? {
            turn_away(&mut tx, new, after).await?;
            tx.commit().await?;
            return Err(StoreError::Quota);
        }
        // Every run of an image reads the source again, so there is nothing to build upon.
        let image: bool = sqlx::query_scalar(
            "SELECT json_type(settings, '$.image') IS NOT NULL FROM jobs
             WHERE id = ? AND device_id = ?",
        )
        .bind(new.job)
        .bind(new.device)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(false);
        let baseline = match image {
            true => None,
            false => baseline(&mut tx, new).await?,
        };
        let kind = match baseline {
            Some(_) => new.kind,
            None => BackupKind::Full,
        };
        // The one that got furthest; nothing it listed is taken over once it has changed. Of the
        // same kind: a full run may not go on with what another one took over unread. And only
        // within one order if a full one was asked for: whoever does wants every file read again.
        let resumes: Option<i64> = sqlx::query_scalar(
            "SELECT run_id FROM run_pages JOIN runs ON runs.id = run_id
             WHERE job_id = ?1 AND state = 'failed' AND kind = ?2 AND NOT ?5
               AND (NOT ?3 OR ?4 IN (runs.id, first_try))
             GROUP BY run_id ORDER BY COUNT(*) DESC, run_id DESC LIMIT 1",
        )
        .bind(new.job)
        .bind(name(kind)?)
        .bind(new.kind == BackupKind::Full)
        .bind(first_try)
        .bind(image)
        .fetch_optional(&mut *tx)
        .await?;
        let run: Option<i64> = sqlx::query_scalar(
            "INSERT INTO runs (device_id, job_id, kind, started_by, started_ms, sign_ms, baseline,
                               resumes, first_try, local, connected)
             SELECT device_id, id, ?1, ?2, ?3, ?3, ?4, ?5, ?6, ?9, ?10 FROM jobs
             WHERE id = ?7 AND device_id = ?8
             RETURNING id",
        )
        .bind(name(kind)?)
        .bind(started_by(new.trigger)?)
        .bind(now_ms())
        .bind(baseline)
        .bind(resumes)
        .bind(first_try)
        .bind(new.job)
        .bind(new.device)
        .bind(new.trigger == Trigger::Local)
        .bind(new.trigger == Trigger::Connected)
        .fetch_optional(&mut *tx)
        .await?;
        let run = run.ok_or(StoreError::NoJob(new.job))?;
        let (paths, platform): (Option<String>, String) = sqlx::query_as(
            "SELECT json_extract(settings, '$.paths'), platform
             FROM jobs JOIN devices ON devices.id = device_id WHERE jobs.id = ?",
        )
        .bind(new.job)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Registered {
            run,
            kind,
            baseline,
            resumes,
            paths: paths
                .map(|paths| from_json(&paths))
                .transpose()?
                .unwrap_or_default(),
            platform: parse(&platform)?,
            image,
        })
    }

    /// Ends runs without a sign of life since `before_ms`, and those that go on although the admin
    /// cancelled them before that. What they had listed
    /// stays for the next run of the job.
    pub async fn fail_runs(&self, before_ms: i64, why: GivenUp) -> Result<Vec<i64>, StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let ended: Vec<i64> = sqlx::query_scalar(
            "UPDATE runs SET state = iif(cancel, 'cancelled', 'failed'), finished_ms = ?1,
               ended_by = iif(cancel, NULL, ?3)
             WHERE state = 'running' AND (sign_ms < ?2 OR cancel_ms < ?2) RETURNING id",
        )
        .bind(now_ms())
        .bind(before_ms)
        .bind(name(why)?)
        .fetch_all(&mut *tx)
        .await?;
        forget_cancelled(&mut tx, &ended).await?;
        tx.commit().await?;
        Ok(ended)
    }

    /// Ends one run that is still running, for this reason. One that was cancelled ends as that.
    /// `false` when it was over already.
    pub async fn give_up(&self, of: RunOf, why: GivenUp) -> Result<bool, StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let quota = (why == GivenUp::Quota)
            .then(|| name(StoppedFor::Quota))
            .transpose()?;
        let ended = sqlx::query(
            "UPDATE runs SET state = iif(cancel, 'cancelled', 'failed'), finished_ms = ?,
               ended_by = iif(cancel, NULL, ?), stopped_for = iif(cancel, NULL, ?)
             WHERE state = 'running' AND id = ? AND device_id = ?",
        )
        .bind(now_ms())
        .bind(name(why)?)
        .bind(quota.as_deref())
        .bind(of.run)
        .bind(of.device)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if ended == 0 {
            return Ok(false);
        }
        forget_cancelled(&mut tx, &[of.run]).await?;
        if quota.is_some() {
            // Nobody goes on with it, so that its space comes back.
            sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
                .bind(of.run)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Forgets the file lists of runs that broke off before `before_ms`: no run went on with them.
    pub async fn forget_broken(&self, before_ms: i64) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM run_pages WHERE run_id IN
             (SELECT id FROM runs WHERE state = 'failed' AND finished_ms < ?
                AND id NOT IN (SELECT resumes FROM runs
                               WHERE state = 'running' AND resumes IS NOT NULL))",
        )
        .bind(before_ms)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// How many pages an earlier run has and where this one is, for a running run that builds upon
    /// it. The list of a snapshot that is deleted meanwhile stays until then.
    pub async fn earlier_page(
        &self,
        of: RunOf,
        earlier: i64,
        page: u32,
    ) -> Result<(u32, Option<ObjectName>), StoreError> {
        self.running(of).await?;
        let row: Option<(u32, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT (SELECT COALESCE(MAX(page) + 1, 0) FROM run_pages WHERE run_id = ?1),
                    (SELECT object FROM run_pages WHERE run_id = ?1 AND page = ?2)
             FROM runs WHERE id = ?3 AND ?1 IN (baseline, resumes)",
        )
        .bind(earlier)
        .bind(page)
        .bind(of.run)
        .fetch_optional(&self.pool)
        .await?;
        let (pages, object) = row.ok_or(StoreError::NoSnapshot(earlier))?;
        Ok((pages, object.map(object_name).transpose()?))
    }

    pub async fn all_running(&self) -> Result<Vec<RunOf>, StoreError> {
        let runs: Vec<(i64, i64)> =
            sqlx::query_as("SELECT device_id, id FROM runs WHERE state = 'running'")
                .fetch_all(&self.pool)
                .await?;
        let of = |(device, run)| RunOf { device, run };
        Ok(runs.into_iter().map(of).collect())
    }

    /// Forgets the lists of deleted snapshots that no running run builds upon any more, see
    /// [`forget_snapshot`].
    pub async fn drop_bases(&self) -> Result<(), StoreError> {
        sqlx::query(
            "DELETE FROM run_pages WHERE run_id IN
               (SELECT id FROM runs WHERE has_snapshot = 0 AND state IN ('succeeded', 'warnings'))
             AND run_id NOT IN
               (SELECT baseline FROM runs WHERE state = 'running' AND baseline IS NOT NULL)",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn devices(&self) -> Result<Vec<i64>, StoreError> {
        Ok(sqlx::query_scalar("SELECT id FROM devices ORDER BY id")
            .fetch_all(&self.pool)
            .await?)
    }

    /// The kind of a run, which must be running.
    pub async fn running(&self, of: RunOf) -> Result<BackupKind, StoreError> {
        let kind: Option<String> = sqlx::query_scalar(
            "SELECT kind FROM runs WHERE id = ? AND device_id = ? AND state = 'running'",
        )
        .bind(of.run)
        .bind(of.device)
        .fetch_optional(&self.pool)
        .await?;
        Ok(parse(&kind.ok_or(StoreError::NotRunning(of.run))?)?)
    }

    pub async fn is_paused(&self, device: i64) -> Result<bool, StoreError> {
        let mut connection = self.quick.acquire().await?;
        Ok(is_paused(&mut connection, device, now_ms()).await?)
    }

    /// Whether the admin wants the run to end. `held`: it waits for the end of a pause.
    pub async fn progress(
        &self,
        of: RunOf,
        stats: &RunStats,
        held: bool,
    ) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "UPDATE runs SET stats = ?, sign_ms = ?, held = ?
             WHERE id = ? AND device_id = ? AND state = 'running' RETURNING cancel",
        )
        .bind(to_json(stats)?)
        .bind(now_ms())
        .bind(held)
        .bind(of.run)
        .bind(of.device)
        .fetch_optional(&self.quick)
        .await?
        .ok_or(StoreError::NotRunning(of.run))
    }

    pub async fn cancel(&self, run: i64) -> Result<(), StoreError> {
        let changed = sqlx::query(
            "UPDATE runs SET cancel = 1, cancel_ms = COALESCE(cancel_ms, ?)
             WHERE id = ? AND state = 'running'",
        )
        .bind(now_ms())
        .bind(run)
        .execute(&self.pool)
        .await?
        .rows_affected();
        (changed == 1)
            .then_some(())
            .ok_or(StoreError::NotRunning(run))
    }

    /// The same page again is fine, another one under its number is not. `files` is how many
    /// files the server counted on it.
    pub async fn insert_page(
        &self,
        of: RunOf,
        page: u32,
        object: &ObjectName,
        files: u32,
    ) -> Result<(), StoreError> {
        let inserted = sqlx::query(
            "INSERT INTO run_pages (run_id, page, object, files)
             SELECT id, ?, ?, ? FROM runs WHERE id = ? AND device_id = ? AND state = 'running'
             ON CONFLICT (run_id, page) DO UPDATE SET object = excluded.object,
               files = excluded.files
             WHERE object = excluded.object",
        )
        .bind(page)
        .bind(object.as_bytes().as_slice())
        .bind(files)
        .bind(of.run)
        .bind(of.device)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if inserted == 0 {
            self.running(of).await?;
            return Err(StoreError::PageConflict { run: of.run, page });
        }
        Ok(())
    }

    /// Fails unless the run is running or already ended just like that: the answer to the first
    /// try may have got lost on the way.
    pub async fn ending(&self, of: RunOf, state: RunState) -> Result<(), StoreError> {
        let current: Option<String> =
            sqlx::query_scalar("SELECT state FROM runs WHERE id = ? AND device_id = ?")
                .bind(of.run)
                .bind(of.device)
                .fetch_optional(&self.pool)
                .await?;
        let current: Option<RunState> = current.as_deref().map(parse).transpose()?;
        match current {
            Some(RunState::Running) => Ok(()),
            // Warnings may have been a success in the device's eyes.
            Some(ended) if ended == state || (ended.has_snapshot() && state.has_snapshot()) => {
                Ok(())
            }
            _ => Err(StoreError::NotRunning(of.run)),
        }
    }

    /// Ends a run. A snapshot has the pages 0 to `pages` - 1. A failed run keeps what it has for the
    /// next one to go on with, a cancelled one nothing.
    pub async fn finish_run(
        &self,
        of: RunOf,
        end: &FinishRun,
        found: Ending<'_>,
        manifests: &Arc<Manifests>,
        lock_clock: &LockClock,
    ) -> Result<(), StoreError> {
        let (state, pages, stats) = (end.state, end.pages, &end.stats);
        let snapshot = state.has_snapshot();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let lock_ms = lock_clock.save(&mut tx, now_ms()).await?;
        let changed = sqlx::query(
            "UPDATE runs SET state = ?, finished_ms = ?, has_snapshot = ?, lock_ms = ?,
             pages = ?, stats = ?,
             report = ?, lacks_path = ?, stopped_for = ?,
             to_compare = (? AND EXISTS (SELECT 1 FROM jobs WHERE jobs.id = job_id
                                         AND json_type(settings, '$.image') IS NULL))
             WHERE id = ? AND device_id = ? AND state = 'running'",
        )
        .bind(name(state)?)
        .bind(now_ms())
        .bind(snapshot)
        .bind(snapshot.then_some(lock_ms))
        .bind(snapshot.then_some(pages))
        .bind(to_json(stats)?)
        .bind(found.report.map(|report| report.as_bytes().as_slice()))
        .bind(found.lacks_path)
        .bind(found.paused.then(|| name(StoppedFor::Paused)).transpose()?)
        .bind(snapshot)
        .bind(of.run)
        .bind(of.device)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed == 0 {
            // The answer to the first try got lost on the way.
            let repeated: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ? AND device_id = ? AND state = ?)",
            )
            .bind(of.run)
            .bind(of.device)
            .bind(name(state)?)
            .fetch_one(&mut *tx)
            .await?;
            return repeated.then_some(()).ok_or(StoreError::NotRunning(of.run));
        }
        if snapshot {
            let complete: bool = sqlx::query_scalar(
                "SELECT COUNT(*) = ?1 AND COALESCE(MAX(page) + 1, 0) = ?1
                 FROM run_pages WHERE run_id = ?2",
            )
            .bind(pages)
            .bind(of.run)
            .fetch_one(&mut *tx)
            .await?;
            if !complete {
                return Err(StoreError::PagesMissing(of.run));
            }
            // The next run builds upon this one, not upon those that broke off before it.
            sqlx::query(
                "DELETE FROM run_pages WHERE run_id IN
                 (SELECT id FROM runs WHERE has_snapshot = 0 AND job_id =
                  (SELECT job_id FROM runs WHERE id = ?))",
            )
            .bind(of.run)
            .execute(&mut *tx)
            .await?;
        }
        forget_cancelled(&mut tx, &[of.run]).await?;
        // The manifest first: were the server to end in between, the next start takes the snapshot
        // in. The other way round there would be one that only the database knows.
        let Some(manifest) = manifest::describe(&mut tx, of.run).await? else {
            tx.commit().await?;
            return Ok(());
        };
        let written = {
            let manifests = manifests.clone();
            blocking(move || manifests.write(&manifest)).await
        };
        #[cfg(feature = "faults")]
        let written = match written {
            Ok(()) => super::faults::reach(manifests.root(), super::faults::Point::Written).await,
            failed => failed,
        };
        let ended = match written {
            Ok(()) => tx.commit().await.map_err(StoreError::from),
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        };
        if ended.is_err() {
            if let Err(error) = self.take_back(of.run, manifests).await {
                eprintln!("error: the manifest of run {} stays: {error}", of.run);
            }
        }
        ended
    }

    /// Removes the manifest of a run whose end the database did not take. Its device hears that it
    /// failed; later the backup would come back by itself, and with it a device that was removed.
    async fn take_back(&self, run: i64, manifests: &Arc<Manifests>) -> Result<(), StoreError> {
        // Nobody can end it as long as this lasts.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let is_there: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ? AND has_snapshot = 1)",
        )
        .bind(run)
        .fetch_one(&mut *tx)
        .await?;
        if !is_there {
            let manifests = manifests.clone();
            blocking(move || manifests.remove(&[run])).await?;
        }
        tx.rollback().await?;
        Ok(())
    }

    /// How many pages a snapshot has.
    pub async fn pages(&self, snapshot: i64) -> Result<u32, StoreError> {
        sqlx::query_scalar("SELECT pages FROM runs WHERE id = ? AND has_snapshot = 1")
            .bind(snapshot)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::NoSnapshot(snapshot))
    }

    /// `None` after the last page only: a reader takes it for the end of the file list.
    pub async fn page(&self, snapshot: i64, page: u32) -> Result<Option<ObjectName>, StoreError> {
        let row: Option<(u32, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT pages, object FROM runs LEFT JOIN run_pages ON run_id = id AND page = ?
             WHERE id = ? AND has_snapshot = 1",
        )
        .bind(page)
        .bind(snapshot)
        .fetch_optional(&self.pool)
        .await?;
        match row {
            None => Err(StoreError::NoSnapshot(snapshot)),
            Some((pages, _)) if page >= pages => Ok(None),
            Some((_, None)) => Err(StoreError::PagesMissing(snapshot)),
            Some((_, Some(object))) => object_name(object).map(Some),
        }
    }

    /// Every page in use, each one once for a device: snapshots that did not change share theirs.
    /// In the order of the devices. Fails when a snapshot lacks a page.
    pub async fn pages_in_use(&self) -> Result<Vec<PageInUse>, StoreError> {
        let incomplete: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM runs WHERE has_snapshot = 1
             AND pages <> (SELECT COUNT(*) FROM run_pages WHERE run_id = runs.id) LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        if let Some(snapshot) = incomplete {
            return Err(StoreError::PagesMissing(snapshot));
        }
        // With a single MAX() SQLite takes the other columns from the row that has it.
        let rows: Vec<(i64, i64, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT device_id, run_id, MAX(iif(has_snapshot, 2, state = 'running')), object
             FROM run_pages JOIN runs ON runs.id = run_id
             GROUP BY device_id, object ORDER BY device_id",
        )
        .fetch_all(&self.pool)
        .await?;
        let page = |(device, run, weight, object)| {
            Ok(PageInUse {
                device,
                run,
                is_needed: weight > 0,
                is_backup: weight == 2,
                object: object_name(object)?,
            })
        };
        rows.into_iter().map(page).collect()
    }

    /// Where the report of a run lies, and what the server says about one without.
    pub async fn report(&self, run: i64) -> Result<(Option<ObjectName>, Report), StoreError> {
        type Row = (Option<Vec<u8>>, Option<String>, Option<String>);
        let row: Option<Row> =
            sqlx::query_as("SELECT report, ended_by, stopped_for FROM runs WHERE id = ?")
                .bind(run)
                .fetch_optional(&self.pool)
                .await?;
        let (report, given_up, stopped_for) = row.unwrap_or_default();
        let given_up: Option<GivenUp> = given_up.as_deref().map(parse).transpose()?;
        let stopped_for: Option<StoppedFor> = stopped_for.as_deref().map(parse).transpose()?;
        let own = match (given_up, stopped_for) {
            (Some(why), _) => why.report(),
            (None, Some(StoppedFor::Quota)) => said(
                reason::QUOTA,
                "the backups of the computer need more than its limit, so no new one begins",
            ),
            // Its device said why.
            (None, Some(StoppedFor::Paused) | None) => Report::default(),
        };
        Ok((report.map(object_name).transpose()?, own))
    }

    pub async fn reports_in_use(&self) -> Result<Vec<ObjectName>, StoreError> {
        let rows: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT report FROM runs WHERE report IS NOT NULL")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter().map(object_name).collect()
    }

    /// The masked lengths of those chunks the device has sent, in the order asked.
    pub async fn known_chunks(
        &self,
        device: i64,
        chunks: &[u128],
    ) -> Result<Vec<Option<u32>>, StoreError> {
        known_chunks(&mut *self.pool.acquire().await?, device, chunks).await
    }

    /// The same, but not before what is being forgotten right now is forgotten: that goes over the
    /// same single connection.
    pub async fn known_after_sweep(
        &self,
        device: i64,
        chunks: &[u128],
    ) -> Result<Vec<Option<u32>>, StoreError> {
        known_chunks(&mut *self.quick.acquire().await?, device, chunks).await
    }

    /// Notes that a run sent a chunk that takes `stored` bytes. `false` when the device is beyond its
    /// limit with it.
    pub async fn add_known_chunk(
        &self,
        of: RunOf,
        chunk: u128,
        masked_len: u32,
        stored: u64,
    ) -> Result<bool, StoreError> {
        let mut tx = self.quick.begin_with("BEGIN IMMEDIATE").await?;
        let new = sqlx::query(
            "INSERT INTO device_chunks (device_id, chunk, masked_len, charged_to)
             VALUES (?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(of.device)
        .bind(chunk.to_be_bytes().as_slice())
        .bind(masked_len)
        .bind(of.run)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        let within = !new || add_fresh(&mut tx, of, stored).await?;
        tx.commit().await?;
        Ok(within)
    }

    /// The same for a page of its file list.
    pub async fn add_fresh_page(&self, of: RunOf, stored: u64) -> Result<bool, StoreError> {
        let mut tx = self.quick.begin_with("BEGIN IMMEDIATE").await?;
        let within = add_fresh(&mut tx, of, stored).await?;
        tx.commit().await?;
        Ok(within)
    }

    /// The chunks that count for a run of the device, each with that run, but for the backups up to
    /// `newest`: those are measured now. Goes through all chunks of the device, only when there is
    /// such a run.
    pub async fn charged_chunks(
        &self,
        device: i64,
        newest: i64,
    ) -> Result<HashMap<u128, i64>, StoreError> {
        let runs: Vec<i64> = sqlx::query_scalar(
            "SELECT run_id FROM fresh_bytes JOIN runs ON runs.id = run_id
             WHERE fresh_bytes.device_id = ? AND bytes > 0 AND NOT (has_snapshot = 1 AND id <= ?)",
        )
        .bind(device)
        .bind(newest)
        .fetch_all(&self.pool)
        .await?;
        if runs.is_empty() {
            return Ok(HashMap::new());
        }
        let rows: Vec<(Vec<u8>, i64)> = sqlx::query_as(
            "SELECT chunk, charged_to FROM device_chunks
             WHERE device_id = ? AND charged_to IN (SELECT value FROM json_each(?))",
        )
        .bind(device)
        .bind(to_json(&runs)?)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(chunk, run)| Ok((short_name(chunk)?, run)))
            .collect()
    }

    /// Takes chunks off the runs they counted for, each only once.
    pub async fn uncharge(&self, device: i64, counted: &[Counted]) -> Result<(), StoreError> {
        let mut tx = self.quick.begin_with("BEGIN IMMEDIATE").await?;
        for Counted { chunk, run, bytes } in counted {
            let was_charged = sqlx::query(
                "UPDATE device_chunks SET charged_to = NULL
                 WHERE device_id = ? AND chunk = ? AND charged_to = ?",
            )
            .bind(device)
            .bind(chunk.to_be_bytes().as_slice())
            .bind(run)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                == 1;
            if was_charged {
                sqlx::query("UPDATE fresh_bytes SET bytes = MAX(bytes - ?, 0) WHERE run_id = ?")
                    .bind(i64::try_from(*bytes).unwrap_or(i64::MAX))
                    .bind(run)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// The next chunks a device has sent, in their order.
    pub async fn chunks_after(
        &self,
        device: i64,
        after: Option<u128>,
    ) -> Result<Vec<u128>, StoreError> {
        let after = after.map_or(Vec::new(), |chunk| chunk.to_be_bytes().to_vec());
        let rows: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT chunk FROM device_chunks WHERE device_id = ? AND chunk > ?
             ORDER BY chunk LIMIT 10000",
        )
        .bind(device)
        .bind(after)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(short_name).collect()
    }

    /// Forgets that a device has sent these chunks, but for those `kept` names. Asked once nobody
    /// can add one: a run holds a chunk before it is noted here.
    pub async fn forget_known(
        &self,
        device: i64,
        chunks: &[u128],
        kept: impl Fn(u128) -> bool,
    ) -> Result<(), StoreError> {
        let unnamed: Vec<u128> = chunks.iter().copied().filter(|one| !kept(*one)).collect();
        for some in unnamed.chunks(1000) {
            let mut tx = self.quick.begin_with("BEGIN IMMEDIATE").await?;
            for chunk in some.iter().filter(|chunk| !kept(**chunk)) {
                sqlx::query("DELETE FROM device_chunks WHERE device_id = ? AND chunk = ?")
                    .bind(device)
                    .bind(chunk.to_be_bytes().as_slice())
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
        }
        Ok(())
    }

    /// After a sweep, but for those `kept` names, as in [`Self::forget_known`]. Rows left behind do
    /// no harm: the disk is always asked as well.
    pub async fn forget_chunks(
        &self,
        chunks: &[u128],
        kept: impl Fn(u128) -> bool,
    ) -> Result<(), StoreError> {
        for some in chunks.chunks(1000) {
            let mut tx = self.quick.begin_with("BEGIN IMMEDIATE").await?;
            for chunk in some.iter().filter(|chunk| !kept(**chunk)) {
                sqlx::query(
                    "DELETE FROM device_chunks
                     WHERE device_id IN (SELECT id FROM devices) AND chunk = ?",
                )
                .bind(chunk.to_be_bytes().as_slice())
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
        }
        Ok(())
    }
}

fn short_name(bytes: Vec<u8>) -> Result<u128, StoreError> {
    let bytes = <[u8; 16]>::try_from(bytes)
        .map_err(|_| sqlx::Error::Decode("a short name has 16 bytes".into()))?;
    Ok(u128::from_be_bytes(bytes))
}

async fn known_chunks(
    connection: &mut SqliteConnection,
    device: i64,
    chunks: &[u128],
) -> Result<Vec<Option<u32>>, StoreError> {
    let mut known = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        known.push(
            sqlx::query_scalar(
                "SELECT masked_len FROM device_chunks WHERE device_id = ? AND chunk = ?",
            )
            .bind(device)
            .bind(chunk.to_be_bytes().as_slice())
            .fetch_optional(&mut *connection)
            .await?,
        );
    }
    Ok(known)
}

/// Whether the access of a device was taken away.
pub(crate) async fn is_detached(
    connection: &mut SqliteConnection,
    device: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM devices WHERE id = ? AND detached_ms IS NOT NULL)",
    )
    .bind(device)
    .fetch_one(connection)
    .await
}

/// Ends the runs of a device as if the admin had cancelled each, and names them.
pub(super) async fn cancel_all(
    tx: &mut SqliteConnection,
    device: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    let ended: Vec<i64> = sqlx::query_scalar(
        "UPDATE runs SET state = 'cancelled', cancel = 1, cancel_ms = COALESCE(cancel_ms, ?1),
           finished_ms = ?1
         WHERE state = 'running' AND device_id = ?2 RETURNING id",
    )
    .bind(now_ms())
    .bind(device)
    .fetch_all(&mut *tx)
    .await?;
    forget_cancelled(tx, &ended).await?;
    Ok(ended)
}

/// Every single backup that goes, goes here: part of a transaction. Changes nothing when it fails.
/// Those that go with their job or device ask the clock of the lock period as well.
pub(super) async fn forget_snapshot(
    tx: &mut SqliteConnection,
    lock_clock: &LockClock,
    run: i64,
) -> Result<(), StoreError> {
    if let Some(until) = lock_clock.hold(&mut *tx, Going::Snapshot(run)).await? {
        return Err(StoreError::Locked { id: run, until });
    }
    let restoring: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM commands WHERE snapshot_id = ? AND result IS NULL)",
    )
    .bind(run)
    .fetch_one(&mut *tx)
    .await?;
    if restoring {
        return Err(StoreError::Restoring(run));
    }
    let kept: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ? AND has_snapshot = 1 AND kept IS NOT NULL)",
    )
    .bind(run)
    .fetch_one(&mut *tx)
    .await?;
    if kept {
        return Err(StoreError::Kept(run));
    }
    let deleted = sqlx::query("UPDATE runs SET has_snapshot = 0 WHERE id = ? AND has_snapshot = 1")
        .bind(run)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(StoreError::NoSnapshot(run));
    }
    // Whoever deletes a backup to make room may start one at once. No device can delete one.
    sqlx::query("DELETE FROM fresh_bytes WHERE run_id = ?")
        .bind(run)
        .execute(&mut *tx)
        .await?;
    // A running run may have taken files over from its list and goes by it until it ends. After that
    // `Db::drop_bases` forgets it.
    sqlx::query(
        "DELETE FROM run_pages WHERE run_id = ?1
         AND NOT EXISTS (SELECT 1 FROM runs WHERE state = 'running' AND baseline = ?1)",
    )
    .bind(run)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Counts what a run wrote, and tells whether its device stays within its limit and a twentieth more:
/// the numbers of a compressed store come out a little otherwise each time.
async fn add_fresh(tx: &mut SqliteConnection, of: RunOf, stored: u64) -> Result<bool, StoreError> {
    sqlx::query(
        "INSERT INTO fresh_bytes (run_id, device_id, bytes) VALUES (?, ?, ?)
         ON CONFLICT (run_id) DO UPDATE SET bytes = bytes + excluded.bytes",
    )
    .bind(of.run)
    .bind(of.device)
    .bind(i64::try_from(stored).unwrap_or(i64::MAX))
    .execute(&mut *tx)
    .await?;
    Ok(!is_beyond_quota(tx, of.device).await?)
}

/// Whether what a device has on the disk, measured or written since, is beyond its limit and a
/// little more.
async fn is_beyond_quota(tx: &mut SqliteConnection, device: i64) -> Result<bool, sqlx::Error> {
    let beyond: Option<bool> = sqlx::query_scalar(concat!(
        "SELECT quota_bytes IS NOT NULL
           AND (SELECT COALESCE(SUM(bytes), 0) FROM fresh_bytes WHERE device_id = devices.id)
               + iif(",
        use_holds!(),
        ", COALESCE(used_bytes, 0), 0) > quota_bytes + quota_bytes / 20
         FROM devices WHERE id = ?"
    ))
    .bind(device)
    .fetch_optional(tx)
    .await?;
    Ok(beyond.unwrap_or(false))
}

/// Whether the backups of a device take as much as it may have, or what runs left behind is beyond
/// that. Only by a measurement of the backups it has now: after some were deleted the old number
/// must not keep it from backing up, and the next one is a matter of minutes.
pub(crate) async fn is_over_quota(
    tx: &mut SqliteConnection,
    device: i64,
) -> Result<bool, sqlx::Error> {
    if is_beyond_quota(tx, device).await? {
        return Ok(true);
    }
    let over: Option<bool> = sqlx::query_scalar(concat!(
        "SELECT COALESCE(used_bytes >= quota_bytes, 0) AND ",
        use_holds!(),
        " FROM devices WHERE id = ?"
    ))
    .bind(device)
    .fetch_optional(tx)
    .await?;
    Ok(over.unwrap_or(false))
}

/// Leaves a failed run behind for a backup that may not begin, so that the admin sees it. An agent
/// that tries the same again leaves no second one.
async fn turn_away(
    tx: &mut SqliteConnection,
    new: NewRun,
    after: Option<i64>,
) -> Result<(), StoreError> {
    let settings: Option<String> =
        sqlx::query_scalar("SELECT settings FROM jobs WHERE id = ? AND device_id = ?")
            .bind(new.job)
            .bind(new.device)
            .fetch_optional(&mut *tx)
            .await?;
    let settings: JobSettings = from_json(&settings.ok_or(StoreError::NoJob(new.job))?)?;
    let now_ms = now_ms();
    let by_hand = matches!(new.trigger, Trigger::Manual | Trigger::Local) && after.is_none();
    if !by_hand {
        // The start does not say which time of the schedule it is for, so half the shortest time
        // between two of them tells the next one from another try.
        let since_ms = now_ms - shortest_gap_ms(&settings.schedules) / 2;
        let noted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE job_id = ? AND stopped_for = 'quota'
                            AND started_ms > ? AND started_ms <= ?)",
        )
        .bind(new.job)
        .bind(since_ms)
        .bind(now_ms)
        .fetch_one(&mut *tx)
        .await?;
        if noted {
            return Ok(());
        }
    }
    sqlx::query(
        "INSERT INTO runs (device_id, job_id, kind, started_by, local, connected, state,
                           stopped_for, started_ms, sign_ms, finished_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'failed', ?7, ?8, ?8, ?8)",
    )
    .bind(new.device)
    .bind(new.job)
    .bind(name(new.kind)?)
    .bind(started_by(new.trigger)?)
    .bind(new.trigger == Trigger::Local)
    .bind(new.trigger == Trigger::Connected)
    .bind(name(StoppedFor::Quota)?)
    .bind(now_ms)
    .execute(tx)
    .await?;
    Ok(())
}

/// The shortest time between two backups a schedule names; a day without one.
fn shortest_gap_ms(schedules: &[Schedule]) -> i64 {
    const DAY: i64 = 24 * 60;
    const WEEK: i64 = 7 * DAY;
    let times: BTreeSet<i64> = schedules
        .iter()
        .flat_map(|schedule| {
            let minute = i64::from(schedule.minute);
            let days = schedule.weekdays.iter();
            days.map(move |day| i64::from(*day) * DAY + minute)
        })
        .collect();
    let Some(last) = times.last() else {
        return DAY * 60 * 1000;
    };
    let mut before = last - WEEK;
    let mut shortest = WEEK;
    for time in times {
        shortest = shortest.min(time - before);
        before = time;
    }
    shortest * 60 * 1000
}

/// As the database spells it; the columns beside it tell the rest.
fn started_by(trigger: Trigger) -> Result<String, sqlx::Error> {
    name(match trigger {
        Trigger::Local => Trigger::Manual,
        Trigger::Connected => Trigger::Schedule,
        other => other,
    })
}

/// The snapshot a run compares with: the last one of the job, or its last full one.
async fn baseline(tx: &mut SqliteConnection, new: NewRun) -> Result<Option<i64>, StoreError> {
    let full_only = match new.kind {
        BackupKind::Full => return Ok(None),
        BackupKind::Incremental => false,
        BackupKind::Differential => true,
    };
    Ok(sqlx::query_scalar(
        "SELECT MAX(id) FROM runs
         WHERE job_id = ? AND has_snapshot = 1 AND (kind = 'full' OR NOT ?)",
    )
    .bind(new.job)
    .bind(full_only)
    .fetch_one(tx)
    .await?)
}

/// Nobody goes on with a run the admin wanted to end.
async fn forget_cancelled(tx: &mut SqliteConnection, runs: &[i64]) -> Result<(), sqlx::Error> {
    for run in runs {
        sqlx::query(
            "DELETE FROM run_pages WHERE run_id IN
             (SELECT id FROM runs WHERE id = ? AND has_snapshot = 0
              AND (cancel OR state = 'cancelled'))",
        )
        .bind(run)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

pub(super) fn object_name(bytes: Vec<u8>) -> Result<ObjectName, StoreError> {
    let bytes = <[u8; 32]>::try_from(bytes)
        .map_err(|_| sqlx::Error::Decode("an object name has 32 bytes".into()))?;
    Ok(ObjectName::from_bytes(bytes))
}
