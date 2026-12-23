//! How much the store takes and how much is free.

use hangar_backup_protocol::admin::MAX_STATISTICS_DAYS;

use super::error::StoreError;
use super::turns::blocking;
use super::{ObjectError, Store};

impl Store {
    /// What chunks and file lists take on the disk. Looks at every file of the store, or gives up
    /// with `None` once `stop` says so.
    pub async fn stored_bytes(
        &self,
        stop: impl Fn() -> bool + Send + 'static,
    ) -> Result<Option<u64>, StoreError> {
        let (chunks, pages) = (self.chunks.clone(), self.pages.clone());
        blocking(move || {
            let total = || {
                let Some(chunks) = chunks.total_bytes(&stop)? else {
                    return Ok(None);
                };
                Ok(pages.total_bytes(&stop)?.map(|pages| chunks + pages))
            };
            Ok(total().map_err(ObjectError::Io)?)
        })
        .await
    }

    /// Notes what the store takes, for the statistics: the last measurement of each hour stays.
    pub async fn note_storage(
        &self,
        now_ms: i64,
        stored: u64,
        free: Option<u64>,
    ) -> Result<(), StoreError> {
        let number = |bytes: u64| i64::try_from(bytes).unwrap_or(i64::MAX);
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT OR REPLACE INTO storage_samples VALUES (?, ?, ?, ?)")
            .bind(now_ms.div_euclid(60 * 60 * 1000))
            .bind(now_ms)
            .bind(number(stored))
            .bind(free.map(number))
            .execute(&mut *tx)
            .await?;
        // One day more than anybody can ask for: clocks differ.
        sqlx::query("DELETE FROM storage_samples WHERE measured_ms < ?")
            .bind(now_ms - (i64::from(MAX_STATISTICS_DAYS) + 1) * 24 * 60 * 60 * 1000)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether there is a measurement from after `since_ms`.
    pub async fn storage_noted_since(&self, since_ms: i64) -> Result<bool, StoreError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM storage_samples WHERE measured_ms > ?)",
        )
        .bind(since_ms)
        .fetch_one(&self.db.pool)
        .await?)
    }

    /// Makes the database full as it is now, or lifts that again. For tests only: SQLite keeps
    /// the limit per connection, so every connection is taken and given back.
    #[cfg(feature = "faults")]
    pub async fn fill_database(&self, full: bool) -> Result<(), StoreError> {
        for pool in [&self.db.pool, &self.db.quick] {
            let mut connections = Vec::new();
            for _ in 0..pool.options().get_max_connections() {
                let mut connection = pool.acquire().await?;
                let pages: i64 = match full {
                    true => {
                        sqlx::query_scalar("PRAGMA page_count")
                            .fetch_one(&mut *connection)
                            .await?
                    }
                    // SQLite's default.
                    false => 4_294_967_294,
                };
                // A number the database gave, or a constant; a pragma takes no parameter.
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "PRAGMA max_page_count = {pages}"
                )))
                .execute(&mut *connection)
                .await?;
                connections.push(connection);
            }
        }
        Ok(())
    }

    pub async fn free_bytes(&self) -> Result<u64, StoreError> {
        let chunks = self.chunks.clone();
        blocking(move || Ok(chunks.free_bytes().map_err(ObjectError::Io)?)).await
    }

    /// The size of the disk the store lies on.
    pub async fn disk_bytes(&self) -> Result<u64, StoreError> {
        let chunks = self.chunks.clone();
        blocking(move || Ok(chunks.disk_bytes().map_err(ObjectError::Io)?)).await
    }
}
