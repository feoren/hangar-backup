//! SQLite: opening, tables and the key the database belongs to. Runs are in `runs.rs`. Every value
//! is bound, every statement is fixed text.

use std::path::Path;
use std::time::Duration;

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

use super::StoreError;

const MAX_CONNECTIONS: u32 = 8;
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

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

    /// No new command takes a number from before this start. An agent that stays on knows the last
    /// ones by their number and answers one it knows without doing anything, so after the database
    /// was made anew or an older one put back a backup would count as done that never ran. Nobody
    /// knows how far the lost database had counted, but no server gives a thousand commands a second.
    /// Restores have their number from here as well.
    pub async fn skip_command_ids(&self, now_ms: i64) -> Result<(), StoreError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "INSERT INTO sqlite_sequence (name, seq) SELECT 'commands', 0
             WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'commands')",
        )
        .execute(&mut *tx)
        .await?;
        // Never back, whatever the clock says.
        sqlx::query("UPDATE sqlite_sequence SET seq = MAX(seq, ?) WHERE name = 'commands'")
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn close(&self) {
        self.quick.close().await;
        self.pool.close().await;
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
