//! SQLite: runs, snapshots and the names of their file list pages. Every value is bound, every
//! statement is fixed text.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hangar_backup_protocol::RunState;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

use super::objects::ObjectName;
use super::StoreError;

const MAX_CONNECTIONS: u32 = 8;
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Db(SqlitePool);

impl Db {
    /// Creates the file when it is missing. An existing one stays as it is until
    /// [`Db::migrate`].
    pub async fn open(path: &Path) -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            // A snapshot reported as finished survives a power failure.
            .synchronous(SqliteSynchronous::Full)
            .foreign_keys(true)
            // The container's root file system is read-only, there is no folder for these.
            .pragma("temp_store", "MEMORY")
            .busy_timeout(BUSY_TIMEOUT);
        let pool = SqlitePoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .connect_with(options)
            .await?;
        Ok(Self(pool))
    }

    /// Brings the tables up to date.
    pub async fn migrate(&self) -> Result<(), StoreError> {
        sqlx::migrate!("./migrations").run(&self.0).await?;
        Ok(())
    }

    pub async fn close(&self) {
        self.0.close().await;
    }

    /// `None` in a new database, which may not have any table yet.
    pub async fn key_id(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let has_tables: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'meta')")
                .fetch_one(&self.0)
                .await?;
        if !has_tables {
            return Ok(None);
        }
        Ok(
            sqlx::query_scalar("SELECT value FROM meta WHERE key = 'key_id'")
                .fetch_optional(&self.0)
                .await?,
        )
    }

    pub async fn set_key_id(&self, id: &[u8]) -> Result<(), StoreError> {
        sqlx::query("INSERT INTO meta (key, value) VALUES ('key_id', ?)")
            .bind(id)
            .execute(&self.0)
            .await?;
        Ok(())
    }

    pub async fn insert_run(&self) -> Result<i64, StoreError> {
        Ok(
            sqlx::query("INSERT INTO runs (state, started_ms) VALUES ('running', ?)")
                .bind(now_ms())
                .execute(&self.0)
                .await?
                .last_insert_rowid(),
        )
    }

    /// Runs cut off by the end of the last server. Left running they would block every sweep.
    pub async fn fail_running_runs(&self) -> Result<(), StoreError> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "DELETE FROM run_pages WHERE run_id IN (SELECT id FROM runs WHERE state = 'running')",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE runs SET state = 'failed', finished_ms = ? WHERE state = 'running'")
            .bind(now_ms())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn any_running(&self) -> Result<bool, StoreError> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM runs WHERE state = 'running')")
                .fetch_one(&self.0)
                .await?,
        )
    }

    pub async fn check_running(&self, run: i64) -> Result<(), StoreError> {
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE id = ? AND state = 'running')",
        )
        .bind(run)
        .fetch_one(&self.0)
        .await?;
        running.then_some(()).ok_or(StoreError::NotRunning(run))
    }

    /// The same page again is fine, another one under its number is not.
    pub async fn insert_page(
        &self,
        run: i64,
        page: u32,
        object: &ObjectName,
    ) -> Result<(), StoreError> {
        let inserted = sqlx::query(
            "INSERT INTO run_pages (run_id, page, object)
             SELECT id, ?, ? FROM runs WHERE id = ? AND state = 'running'
             ON CONFLICT (run_id, page) DO UPDATE SET object = excluded.object
             WHERE object = excluded.object",
        )
        .bind(page)
        .bind(object.as_bytes().as_slice())
        .bind(run)
        .execute(&self.0)
        .await?
        .rows_affected();
        if inserted == 0 {
            self.check_running(run).await?;
            return Err(StoreError::PageConflict { run, page });
        }
        Ok(())
    }

    /// Ends a run. Only a snapshot keeps its file list, and it has the pages 0 to `pages` - 1.
    pub async fn finish_run(
        &self,
        run: i64,
        state: RunState,
        pages: u32,
    ) -> Result<(), StoreError> {
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let changed = sqlx::query(
            "UPDATE runs SET state = ?, finished_ms = ?, pages = ?
             WHERE id = ? AND state = 'running'",
        )
        .bind(state_name(state))
        .bind(now_ms())
        .bind(state.has_snapshot().then_some(pages))
        .bind(run)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(StoreError::NotRunning(run));
        }
        if state.has_snapshot() {
            let complete: bool = sqlx::query_scalar(
                "SELECT COUNT(*) = ?1 AND COALESCE(MAX(page) + 1, 0) = ?1
                 FROM run_pages WHERE run_id = ?2",
            )
            .bind(pages)
            .bind(run)
            .fetch_one(&mut *tx)
            .await?;
            if !complete {
                return Err(StoreError::PagesMissing(run));
            }
        } else {
            sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
                .bind(run)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete_snapshot(&self, run: i64) -> Result<(), StoreError> {
        let deleted =
            sqlx::query("DELETE FROM runs WHERE id = ? AND state IN ('succeeded', 'warnings')")
                .bind(run)
                .execute(&self.0)
                .await?
                .rows_affected();
        (deleted == 1)
            .then_some(())
            .ok_or(StoreError::NoSnapshot(run))
    }

    /// `None` after the last page only: a reader takes it for the end of the file list.
    pub async fn page(&self, snapshot: i64, page: u32) -> Result<Option<ObjectName>, StoreError> {
        let row: Option<(u32, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT pages, object FROM runs LEFT JOIN run_pages ON run_id = id AND page = ?
             WHERE id = ? AND state IN ('succeeded', 'warnings')",
        )
        .bind(page)
        .bind(snapshot)
        .fetch_optional(&self.0)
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
            "SELECT id FROM runs WHERE state IN ('succeeded', 'warnings')
             AND pages <> (SELECT COUNT(*) FROM run_pages WHERE run_id = runs.id) LIMIT 1",
        )
        .fetch_optional(&self.0)
        .await?;
        if let Some(snapshot) = incomplete {
            return Err(StoreError::PagesMissing(snapshot));
        }
        let rows: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT MIN(run_id), object FROM run_pages GROUP BY object")
                .fetch_all(&self.0)
                .await?;
        rows.into_iter()
            .map(|(run, object)| Ok((run, object_name(object)?)))
            .collect()
    }
}

fn object_name(bytes: Vec<u8>) -> Result<ObjectName, StoreError> {
    let bytes = <[u8; 32]>::try_from(bytes)
        .map_err(|_| sqlx::Error::Decode("an object name has 32 bytes".into()))?;
    Ok(ObjectName::from_bytes(bytes))
}

fn state_name(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Succeeded => "succeeded",
        RunState::Warnings => "warnings",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
    }
}

/// Unix milliseconds; a clock before 1970 reads as 0.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}
