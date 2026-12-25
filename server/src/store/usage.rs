//! How much the store takes and how much is free.

use std::collections::HashSet;
use std::io;

use hangar_backup_protocol::admin::MAX_STATISTICS_DAYS;

use super::error::StoreError;
use super::reading::read_listing;
use super::runs::{object_name, use_holds};
use super::turns::blocking;
use super::{ObjectError, Store};

/// A device whose backups are others than when it was measured last.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Unmeasured {
    pub device: i64,
    /// The newest backup it has now, and which ones it has.
    newest: i64,
    backups: String,
}

/// A file system gives a file whole blocks, and an entry on top: a million tiny chunks take far more
/// than their bytes.
const SMALLEST_BYTES: u64 = 4096;

/// What an object of so many bytes counts for the use and the limit of a device. 0 is one that is
/// not there.
pub(super) fn charged(bytes: u64) -> u64 {
    match bytes {
        0 => 0,
        bytes => bytes.max(SMALLEST_BYTES),
    }
}

impl Store {
    /// The devices whose use has to be measured anew, those with a limit first.
    pub async fn unmeasured(&self) -> Result<Vec<Unmeasured>, StoreError> {
        Ok(sqlx::query_as(concat!(
            "SELECT devices.id AS device, COALESCE(MAX(runs.id), 0) AS newest,
                    COUNT(runs.id) || '/' || COALESCE(SUM(runs.id), 0) AS backups
             FROM devices LEFT JOIN runs ON runs.device_id = devices.id AND has_snapshot = 1
             GROUP BY devices.id
             HAVING used_until IS NOT newest OR NOT ",
            use_holds!(),
            " ORDER BY quota_bytes IS NULL, COALESCE(used_ms, 0), devices.id"
        ))
        .fetch_all(&self.db.pool)
        .await?)
    }

    /// Measures what the chunks of a device's backups take on the disk, each once and as
    /// [`charged`] says, and keeps it. Reads each page of its lists once: backups share those that did
    /// not change. A list that is damaged or went meanwhile counts for nothing. `false` once `stop`
    /// says so.
    ///
    /// What runs that broke off had sent and a new backup names now counts with the backup from here
    /// on, so it no longer counts for them. What no backup names still does.
    pub async fn measure_device(
        &self,
        of: &Unmeasured,
        now_ms: i64,
        stop: impl Fn() -> bool,
    ) -> Result<bool, StoreError> {
        let pages: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT MIN(run_id) AS first, object FROM run_pages JOIN runs ON runs.id = run_id
             WHERE device_id = ? AND has_snapshot = 1 GROUP BY object ORDER BY first",
        )
        .bind(of.device)
        .fetch_all(&self.db.pool)
        .await?;
        let measured: Option<i64> =
            sqlx::query_scalar("SELECT used_until FROM devices WHERE id = ?")
                .bind(of.device)
                .fetch_optional(&self.db.pool)
                .await?
                .flatten();
        let mut seen: HashSet<u128> = HashSet::new();
        // `named`: what only backups name that were not measured yet, with their pages. Those that
        // were come first.
        let (mut used, mut named) = (0, 0);
        for (snapshot, page) in pages {
            if stop() {
                return Ok(false);
            }
            let page = object_name(page)?;
            let (lists, chunks) = (self.pages.clone(), self.chunks.clone());
            let mut known = std::mem::take(&mut seen);
            let (known, bytes, page_bytes) = self
                .work(move || {
                    let refs = match read_listing(&lists, snapshot, page) {
                        Ok(listing) => listing.refs(),
                        Err(error) if error.is_damage() => Vec::new(),
                        Err(error) => return Err(error),
                    };
                    let mut bytes = 0;
                    for chunk in refs {
                        let name = chunks.name_of(&chunk.id);
                        if known.insert(name.short()) {
                            bytes += charged(chunks.stored_len(&name).map_err(ObjectError::Io)?);
                        }
                    }
                    if !lists.is_there() || !chunks.is_there() {
                        // Everything looks missing then, and would count for nothing.
                        return Err(ObjectError::Io(io::ErrorKind::NotFound.into()).into());
                    }
                    let page_bytes = lists.stored_len(&page).map_err(ObjectError::Io)?;
                    Ok((known, bytes, charged(page_bytes)))
                })
                .await?;
            seen = known;
            used += bytes;
            // One that ended since is for the next time, as are the bytes of its run.
            if measured.is_none_or(|until| snapshot > until) && snapshot <= of.newest {
                named += bytes + page_bytes;
            }
        }
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "UPDATE devices SET used_bytes = ?, used_ms = ?, used_until = ?, used_of = ?
             WHERE id = ?",
        )
        .bind(i64::try_from(used).unwrap_or(i64::MAX))
        .bind(now_ms)
        .bind(of.newest)
        .bind(&of.backups)
        .bind(of.device)
        .execute(&mut *tx)
        .await?;
        // Counted with the backups now.
        let own: Vec<i64> = sqlx::query_scalar(
            "DELETE FROM fresh_bytes WHERE device_id = ?1 AND run_id <= ?2
               AND run_id IN (SELECT id FROM runs WHERE device_id = ?1 AND has_snapshot = 1)
             RETURNING bytes",
        )
        .bind(of.device)
        .bind(of.newest)
        .fetch_all(&mut *tx)
        .await?;
        // The backups name more than their runs wrote: the rest came from others.
        let mut from_others = i64::try_from(named).unwrap_or(i64::MAX) - own.iter().sum::<i64>();
        let broken: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT run_id, bytes FROM fresh_bytes JOIN runs ON runs.id = run_id
             WHERE fresh_bytes.device_id = ? AND state <> 'running' AND has_snapshot = 0
             ORDER BY run_id",
        )
        .bind(of.device)
        .fetch_all(&mut *tx)
        .await?;
        for (run, bytes) in broken {
            let counted = bytes.min(from_others);
            if counted <= 0 {
                break;
            }
            from_others -= counted;
            sqlx::query("UPDATE fresh_bytes SET bytes = bytes - ? WHERE run_id = ?")
                .bind(counted)
                .bind(run)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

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
