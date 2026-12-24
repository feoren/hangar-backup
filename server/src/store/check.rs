//! What the check of the store is made of (ADR 0006): the objects the snapshots name, reading one,
//! and what is known to be damaged. When and how fast, `crate::check` decides.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use super::objects::{ObjectKind, ObjectName};
use super::runs::object_name;
use super::{blocking, read_listing, Store, StoreError};

/// Restores that said something within this time are going on.
const RESTORE_SIGN_MS: i64 = 2 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// Names chunks.
    Page,
    /// What a run could not read. Names none.
    Report,
}

/// How an object was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Damage {
    /// Bytes on the disk, and the chunks a page names.
    None(u64, Vec<ObjectName>),
    /// Missing, changed or on a bad sector.
    Damaged,
}

impl Store {
    /// Everything but the chunks that the snapshots need, each once.
    pub async fn named_lists(&self) -> Result<Vec<(ObjectName, ListKind)>, StoreError> {
        let rows: Vec<(Vec<u8>, bool)> = sqlx::query_as(
            "SELECT DISTINCT object, 0 FROM run_pages JOIN runs ON runs.id = run_id
             WHERE has_snapshot = 1
             UNION ALL
             SELECT DISTINCT report, 1 FROM runs WHERE has_snapshot = 1 AND report IS NOT NULL",
        )
        .fetch_all(&self.db.pool)
        .await?;
        let named = rows.into_iter().map(|(object, report)| {
            let kind = match report {
                true => ListKind::Report,
                false => ListKind::Page,
            };
            Ok((object_name(object)?, kind))
        });
        named.collect()
    }

    /// About how many chunks there are, before anything was read.
    pub async fn estimated_chunks(&self) -> Result<u64, StoreError> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT chunk) FROM device_chunks")
            .fetch_one(&self.db.pool)
            .await?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Reads a list whole. Fails only when the store itself is not there.
    pub async fn inspect_list(
        &self,
        name: ObjectName,
        kind: ListKind,
    ) -> Result<Damage, StoreError> {
        let (pages, chunks) = (self.pages.clone(), self.chunks.clone());
        blocking(move || {
            let read = || {
                let bytes = pages.sealed(&name)?.len() as u64;
                let named = match kind {
                    ListKind::Report => Vec::new(),
                    ListKind::Page => {
                        let refs = read_listing(&pages, 0, name)?.refs();
                        refs.iter().map(|chunk| chunks.name_of(&chunk.id)).collect()
                    }
                };
                Ok::<_, StoreError>(Damage::None(bytes, named))
            };
            match read() {
                Err(StoreError::Object(_) | StoreError::FileList { .. }) if pages.is_there() => {
                    Ok(Damage::Damaged)
                }
                read => read,
            }
        })
        .await
    }

    /// The same for a chunk.
    pub async fn inspect_chunk(&self, name: ObjectName) -> Result<Damage, StoreError> {
        let chunks = self.chunks.clone();
        blocking(move || match chunks.sealed(&name) {
            Ok(sealed) => Ok(Damage::None(sealed.len() as u64, Vec::new())),
            Err(_) if chunks.is_there() => Ok(Damage::Damaged),
            Err(error) => Err(error.into()),
        })
        .await
    }

    /// Puts these bytes in the place of an object, if they are really it.
    pub async fn heal(
        &self,
        kind: ObjectKind,
        name: ObjectName,
        sealed: Vec<u8>,
    ) -> Result<bool, StoreError> {
        let objects = self.objects(kind).clone();
        let reserve = self.backup_reserve();
        blocking(move || Ok(objects.heal(&name, &sealed, reserve)?)).await
    }

    /// Changes when a sweep begins to delete.
    pub fn deletions(&self) -> u64 {
        self.deletions.load(Ordering::SeqCst)
    }

    /// Waits for a sweep that is going on.
    pub async fn sweep_over(&self) {
        drop(self.gate.lock().await);
    }

    /// Whether a backup or a restore is going on, to which everything else gives way.
    pub async fn is_busy(&self, now_ms: i64) -> Result<bool, StoreError> {
        let busy = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE state = 'running')
               OR EXISTS (SELECT 1 FROM commands
                          WHERE result IS NULL AND snapshot_id IS NOT NULL AND sign_ms > ?)",
        )
        .bind(now_ms - RESTORE_SIGN_MS)
        .fetch_one(&self.db.pool)
        .await?;
        Ok(busy)
    }

    pub async fn note_damage(&self, kind: ObjectKind, name: ObjectName) -> Result<(), StoreError> {
        sqlx::query("INSERT OR IGNORE INTO damaged_objects (kind, object) VALUES (?, ?)")
            .bind(kind.number())
            .bind(name.as_bytes().as_slice())
            .execute(&self.db.pool)
            .await?;
        Ok(())
    }

    pub async fn forget_damage(
        &self,
        kind: ObjectKind,
        name: ObjectName,
    ) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM damaged_objects WHERE kind = ? AND object = ?")
            .bind(kind.number())
            .bind(name.as_bytes().as_slice())
            .execute(&self.db.pool)
            .await?;
        Ok(())
    }

    pub async fn damage(&self) -> Result<Vec<(ObjectKind, ObjectName)>, StoreError> {
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as("SELECT kind, object FROM damaged_objects")
            .fetch_all(&self.db.pool)
            .await?;
        rows.into_iter()
            .map(|(kind, object)| {
                let kind = ObjectKind::from_number(kind)
                    .ok_or_else(|| sqlx::Error::Decode("no such kind of object".into()))?;
                Ok((kind, object_name(object)?))
            })
            .collect()
    }

    pub(super) async fn damaged_among(
        &self,
        kind: ObjectKind,
        names: &[ObjectName],
    ) -> Result<HashSet<ObjectName>, StoreError> {
        let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM damaged_objects)")
            .fetch_one(&self.db.pool)
            .await?;
        let mut found = HashSet::new();
        if !any {
            return Ok(found);
        }
        let mut connection = self.db.pool.acquire().await?;
        for name in names {
            let damaged: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM damaged_objects WHERE kind = ? AND object = ?)",
            )
            .bind(kind.number())
            .bind(name.as_bytes().as_slice())
            .fetch_one(&mut *connection)
            .await?;
            if damaged {
                found.insert(*name);
            }
        }
        Ok(found)
    }

    /// The snapshots that need one of these lists.
    pub async fn snapshots_with(
        &self,
        lists: &HashSet<ObjectName>,
    ) -> Result<HashSet<i64>, StoreError> {
        if lists.is_empty() {
            return Ok(HashSet::new());
        }
        // One pass over all of them: there may be many damaged lists.
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT run_id, object FROM run_pages JOIN runs ON runs.id = run_id
             WHERE has_snapshot = 1
             UNION ALL
             SELECT id, report FROM runs WHERE has_snapshot = 1 AND report IS NOT NULL",
        )
        .fetch_all(&self.db.pool)
        .await?;
        let mut snapshots = HashSet::new();
        for (run, object) in rows {
            if lists.contains(&object_name(object)?) {
                snapshots.insert(run);
            }
        }
        Ok(snapshots)
    }

    pub async fn set_damaged_snapshots(&self, snapshots: &HashSet<i64>) -> Result<(), StoreError> {
        let any: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM damaged_snapshots)")
            .fetch_one(&self.db.pool)
            .await?;
        if !any && snapshots.is_empty() {
            return Ok(());
        }
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM damaged_snapshots")
            .execute(&mut *tx)
            .await?;
        for snapshot in snapshots {
            // One that was deleted meanwhile needs nothing any more.
            sqlx::query(
                "INSERT INTO damaged_snapshots (run_id)
                 SELECT id FROM runs WHERE id = ? AND has_snapshot = 1",
            )
            .bind(snapshot)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// How many objects are damaged, and the newest `limit` snapshots that need one.
    pub async fn known_damage(&self, limit: usize) -> Result<(u64, Vec<i64>), StoreError> {
        let objects: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM damaged_objects")
            .fetch_one(&self.db.pool)
            .await?;
        let snapshots = sqlx::query_scalar(
            "SELECT run_id FROM damaged_snapshots JOIN runs ON runs.id = run_id
             WHERE has_snapshot = 1 ORDER BY run_id DESC LIMIT ?",
        )
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&self.db.pool)
        .await?;
        Ok((u64::try_from(objects).unwrap_or(0), snapshots))
    }

    /// Changes whenever a backup ended or was deleted.
    pub async fn state_of_backups(&self) -> Result<(i64, i64), StoreError> {
        Ok(sqlx::query_as(
            "SELECT COALESCE(MAX(finished_ms), 0), COALESCE(SUM(has_snapshot), 0) FROM runs",
        )
        .fetch_one(&self.db.pool)
        .await?)
    }

    pub(super) fn objects(&self, kind: ObjectKind) -> &std::sync::Arc<super::Objects> {
        match kind {
            ObjectKind::Chunk => &self.chunks,
            ObjectKind::List => &self.pages,
        }
    }
}
