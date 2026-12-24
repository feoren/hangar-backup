//! SQLite: opening, tables and the key the database belongs to. Runs are in `runs.rs`. Every value
//! is bound, every statement is fixed text.

use std::path::Path;
use std::time::Duration;

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
    SqliteSynchronous,
};
use sqlx::Connection as _;

use super::StoreError;

const MAX_CONNECTIONS: u32 = 8;
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Db {
    pub(super) pool: SqlitePool,
    /// Does not wait for the disk with every write: for what a power failure may take back, such
    /// as progress, and a chunk known to a device that is simply sent again. A later write of
    /// `pool` takes everything before it along to the disk.
    pub(super) quick: SqlitePool,
}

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
        let quick = options.clone().synchronous(SqliteSynchronous::Normal);
        Ok(Self {
            pool: SqlitePoolOptions::new()
                .max_connections(MAX_CONNECTIONS)
                .connect_with(options)
                .await?,
            // One connection: its writers wait here instead of retrying at the file's lock.
            quick: SqlitePoolOptions::new()
                .max_connections(1)
                .connect_lazy_with(quick),
        })
    }

    /// Brings the tables up to date.
    pub async fn migrate(&self) -> Result<(), StoreError> {
        sqlx::migrate!("./migrations").run(&self.pool).await?;
        Ok(())
    }

    /// No new run or command takes a number from before this start. The database may have been made
    /// anew or be an older one, and nobody knows how far the lost one had counted, but no server
    /// gives a thousand numbers a second. An agent that stays on knows the last commands, restores
    /// among them, by their number and answers one it knows without doing anything: a backup would
    /// count as done that never ran. And the second copy may still have a deleted backup under the
    /// number of a run.
    pub async fn skip_used_ids(&self, now_ms: i64) -> Result<(), StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        for table in ["runs", "commands"] {
            sqlx::query(
                "INSERT INTO sqlite_sequence (name, seq) SELECT ?1, 0
                 WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = ?1)",
            )
            .bind(table)
            .execute(&mut *tx)
            .await?;
            // Never back, whatever the clock says.
            sqlx::query("UPDATE sqlite_sequence SET seq = MAX(seq, ?) WHERE name = ?")
                .bind(now_ms)
                .bind(table)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Afterwards the one file holds everything, or this fails and a part is still in its journal,
    /// where the next start finds it. SQLite does that by itself only when the last connection
    /// closes, and of two that close at once each takes the other for the last.
    pub async fn close(&self) -> Result<(), StoreError> {
        self.quick.close().await;
        let written = self.write_back().await;
        self.pool.close().await;
        written
    }

    async fn write_back(&self) -> Result<(), StoreError> {
        let (busy, ..): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
            .fetch_one(&self.pool)
            .await?;
        if busy != 0 {
            return Err(StoreError::NotWritten);
        }
        Ok(())
    }

    /// Whether there is a database without a single table: what a rebuild left behind that lost its
    /// journal. Only looks. Whatever cannot be read is not nothing.
    pub async fn is_blank(path: &Path) -> bool {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .busy_timeout(BUSY_TIMEOUT);
        let Ok(mut connection) = SqliteConnection::connect_with(&options).await else {
            return false;
        };
        let blank = sqlx::query_scalar("SELECT NOT EXISTS (SELECT 1 FROM sqlite_schema)")
            .fetch_one(&mut connection)
            .await;
        connection.close().await.is_ok() && blank.unwrap_or(false)
    }

    /// `None` in a new database, which may not have any table yet.
    pub async fn key_id(&self) -> Result<Option<Vec<u8>>, StoreError> {
        let has_tables: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'meta')")
                .fetch_one(&self.pool)
                .await?;
        if !has_tables {
            return Ok(None);
        }
        Ok(
            sqlx::query_scalar("SELECT value FROM meta WHERE key = 'key_id'")
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn set_key_id(&self, id: &[u8]) -> Result<(), StoreError> {
        sqlx::query("INSERT INTO meta (key, value) VALUES ('key_id', ?)")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
