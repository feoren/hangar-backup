//! The rows of runs, their pages and the chunks a device knows.

use hangar_backup_protocol::{BackupKind, RunState, RunStats, Trigger};

use sqlx::SqliteConnection;

use super::db::Db;
use super::objects::ObjectName;
use super::StoreError;
use crate::clock::now_ms;
use crate::names::{from_json, name, parse, to_json};

/// Who starts a run for what.
#[derive(Debug, Clone, Copy)]
pub struct NewRun {
    pub device: i64,
    pub job: i64,
    pub kind: BackupKind,
    pub trigger: Trigger,
}

/// A run and the device it belongs to: no device touches the runs of another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOf {
    pub device: i64,
    pub run: i64,
}

impl Db {
    /// A run of the same job that is still running has died: the device has one agent, and that
    /// agent starts anew, after a crash or because the answer to its first try got lost.
    /// Also tells the paths of the job, which the file list has to keep to.
    pub async fn insert_run(&self, new: NewRun) -> Result<(i64, Vec<String>), StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let dead: Vec<i64> = sqlx::query_scalar(
            "UPDATE runs SET state = 'failed', finished_ms = ?
             WHERE state = 'running' AND job_id = ? AND device_id = ? RETURNING id",
        )
        .bind(now_ms())
        .bind(new.job)
        .bind(new.device)
        .fetch_all(&mut *tx)
        .await?;
        forget_pages(&mut tx, &dead).await?;
        let run: Option<i64> = sqlx::query_scalar(
            "INSERT INTO runs (device_id, job_id, kind, started_by, started_ms, sign_ms)
             SELECT device_id, id, ?1, ?2, ?3, ?3 FROM jobs WHERE id = ?4 AND device_id = ?5
             RETURNING id",
        )
        .bind(name(new.kind)?)
        .bind(name(new.trigger)?)
        .bind(now_ms())
        .bind(new.job)
        .bind(new.device)
        .fetch_optional(&mut *tx)
        .await?;
        let run = run.ok_or(StoreError::NoJob(new.job))?;
        let paths: String =
            sqlx::query_scalar("SELECT json_extract(settings, '$.paths') FROM jobs WHERE id = ?")
                .bind(new.job)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok((run, from_json(&paths)?))
    }

    /// Ends runs without a sign of life since `before_ms`. Left running they would block every
    /// sweep.
    pub async fn fail_runs(&self, before_ms: i64) -> Result<Vec<i64>, StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let failed: Vec<i64> = sqlx::query_scalar(
            "UPDATE runs SET state = 'failed', finished_ms = ?
             WHERE state = 'running' AND sign_ms < ? RETURNING id",
        )
        .bind(now_ms())
        .bind(before_ms)
        .fetch_all(&mut *tx)
        .await?;
        forget_pages(&mut tx, &failed).await?;
        tx.commit().await?;
        Ok(failed)
    }

    pub async fn any_running(&self) -> Result<bool, StoreError> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM runs WHERE state = 'running')")
                .fetch_one(&self.pool)
                .await?,
        )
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

    /// Whether the admin wants the run to end.
    pub async fn progress(&self, of: RunOf, stats: &RunStats) -> Result<bool, StoreError> {
        sqlx::query_scalar(
            "UPDATE runs SET stats = ?, sign_ms = ?
             WHERE id = ? AND device_id = ? AND state = 'running' RETURNING cancel",
        )
        .bind(to_json(stats)?)
        .bind(now_ms())
        .bind(of.run)
        .bind(of.device)
        .fetch_optional(&self.quick)
        .await?
        .ok_or(StoreError::NotRunning(of.run))
    }

    pub async fn cancel(&self, run: i64) -> Result<(), StoreError> {
        let changed = sqlx::query("UPDATE runs SET cancel = 1 WHERE id = ? AND state = 'running'")
            .bind(run)
            .execute(&self.pool)
            .await?
            .rows_affected();
        (changed == 1)
            .then_some(())
            .ok_or(StoreError::NotRunning(run))
    }

    /// The same page again is fine, another one under its number is not.
    pub async fn insert_page(
        &self,
        of: RunOf,
        page: u32,
        object: &ObjectName,
    ) -> Result<(), StoreError> {
        let inserted = sqlx::query(
            "INSERT INTO run_pages (run_id, page, object)
             SELECT id, ?, ? FROM runs WHERE id = ? AND device_id = ? AND state = 'running'
             ON CONFLICT (run_id, page) DO UPDATE SET object = excluded.object
             WHERE object = excluded.object",
        )
        .bind(page)
        .bind(object.as_bytes().as_slice())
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

    /// Ends a run. Only a snapshot keeps its file list, and it has the pages 0 to `pages` - 1.
    pub async fn finish_run(
        &self,
        of: RunOf,
        state: RunState,
        pages: u32,
        stats: &RunStats,
        report: Option<&ObjectName>,
    ) -> Result<(), StoreError> {
        let snapshot = state.has_snapshot();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed = sqlx::query(
            "UPDATE runs SET state = ?, finished_ms = ?, has_snapshot = ?, pages = ?, stats = ?,
             report = ? WHERE id = ? AND device_id = ? AND state = 'running'",
        )
        .bind(name(state)?)
        .bind(now_ms())
        .bind(snapshot)
        .bind(snapshot.then_some(pages))
        .bind(to_json(stats)?)
        .bind(report.map(|report| report.as_bytes().as_slice()))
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
        } else {
            sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
                .bind(of.run)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The run stays in the history. Not while a device restores from it.
    pub async fn delete_snapshot(&self, run: i64) -> Result<(), StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let restoring: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM commands WHERE snapshot_id = ? AND result IS NULL)",
        )
        .bind(run)
        .fetch_one(&mut *tx)
        .await?;
        if restoring {
            return Err(StoreError::Restoring(run));
        }
        let deleted =
            sqlx::query("UPDATE runs SET has_snapshot = 0 WHERE id = ? AND has_snapshot = 1")
                .bind(run)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        if deleted == 0 {
            return Err(StoreError::NoSnapshot(run));
        }
        sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
            .bind(run)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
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

    /// Every page in use with a snapshot that uses it, each page once: snapshots that did not
    /// change share theirs. Fails when a snapshot lacks a page.
    pub async fn pages_in_use(&self) -> Result<Vec<(i64, ObjectName)>, StoreError> {
        let incomplete: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM runs WHERE has_snapshot = 1
             AND pages <> (SELECT COUNT(*) FROM run_pages WHERE run_id = runs.id) LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        if let Some(snapshot) = incomplete {
            return Err(StoreError::PagesMissing(snapshot));
        }
        let rows: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT MIN(run_id), object FROM run_pages GROUP BY object")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter()
            .map(|(run, object)| Ok((run, object_name(object)?)))
            .collect()
    }

    pub async fn report(&self, run: i64) -> Result<Option<ObjectName>, StoreError> {
        let report: Option<Option<Vec<u8>>> =
            sqlx::query_scalar("SELECT report FROM runs WHERE id = ?")
                .bind(run)
                .fetch_optional(&self.pool)
                .await?;
        report.flatten().map(object_name).transpose()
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
        let mut connection = self.pool.acquire().await?;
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

    pub async fn add_known_chunk(
        &self,
        device: i64,
        chunk: u128,
        masked_len: u32,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO device_chunks (device_id, chunk, masked_len) VALUES (?, ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(device)
        .bind(chunk.to_be_bytes().as_slice())
        .bind(masked_len)
        .execute(&self.quick)
        .await?;
        Ok(())
    }

    /// After a sweep. Rows left behind do no harm: the disk is always asked as well.
    pub async fn forget_chunks(&self, chunks: &[u128]) -> Result<(), StoreError> {
        for some in chunks.chunks(1000) {
            let mut tx = self.quick.begin_with("BEGIN IMMEDIATE").await?;
            for chunk in some {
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

async fn forget_pages(tx: &mut SqliteConnection, runs: &[i64]) -> Result<(), sqlx::Error> {
    for run in runs {
        sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
            .bind(run)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

fn object_name(bytes: Vec<u8>) -> Result<ObjectName, StoreError> {
    let bytes = <[u8; 32]>::try_from(bytes)
        .map_err(|_| sqlx::Error::Decode("an object name has 32 bytes".into()))?;
    Ok(ObjectName::from_bytes(bytes))
}
