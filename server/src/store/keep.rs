//! Backups the admin keeps, whatever retention says (ADR 0006). The mark is in the database and in
//! the manifest, so it survives the loss of the database.

use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::{
    DeletedSnapshots, RefusedDelete, RefusedReason, MAX_DELETE, MAX_KEEP_CHARS,
};

use sqlx::SqliteConnection;

use super::manifest::describe;
use super::runs::forget_snapshot;
use super::{blocking, Store, StoreError};
use crate::activity::note;
use crate::clock::now_ms;
use crate::names::to_json;
use crate::person::Person;

impl Store {
    pub async fn keep_snapshot(&self, snapshot: i64, label: &str) -> Result<(), StoreError> {
        let label = label.trim();
        let fits = (1..=MAX_KEEP_CHARS).contains(&label.chars().count())
            && !label.chars().any(char::is_control);
        if !fits {
            return Err(StoreError::KeepLabel);
        }
        self.mark_kept(snapshot, Some(label)).await
    }

    /// Ends that; the same again is fine.
    pub async fn release_snapshot(&self, snapshot: i64) -> Result<(), StoreError> {
        self.mark_kept(snapshot, None).await
    }

    async fn mark_kept(&self, snapshot: i64, label: Option<&str>) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("UPDATE runs SET kept = ? WHERE id = ? AND has_snapshot = 1")
            .bind(label)
            .bind(snapshot)
            .execute(&mut *tx)
            .await?;
        self.write_manifest(&mut tx, snapshot).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Writes the manifest anew as the database has it. Part of a transaction that holds the lock
    /// for writing, so nothing else can change the run meanwhile. When the server ends before the
    /// commit, a mark in the manifest counts, see [`Store::check_manifests`].
    async fn write_manifest(
        &self,
        tx: &mut SqliteConnection,
        snapshot: i64,
    ) -> Result<(), StoreError> {
        let manifest = describe(tx, snapshot).await?;
        let manifest = manifest.ok_or(StoreError::NoSnapshot(snapshot))?;
        let manifests = self.manifests.clone();
        blocking(move || manifests.write(&manifest)).await?;
        // The copy has the manifest as it was.
        sqlx::query("UPDATE copied_manifests SET stale = 1 WHERE run_id = ?")
            .bind(snapshot)
            .execute(tx)
            .await?;
        Ok(())
    }

    /// The mark in the database and the one in the manifest differ: one of the two is older, or the
    /// server ended between writing them. Whichever has it counts: rather keep one too many.
    pub(super) async fn adopt_mark(&self, snapshot: i64) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        let manifests = self.manifests.clone();
        let written = blocking(move || manifests.read(snapshot)).await?;
        let Some(written) = written else {
            return Ok(());
        };
        let known: Option<Option<String>> =
            sqlx::query_scalar("SELECT kept FROM runs WHERE id = ? AND has_snapshot = 1")
                .bind(snapshot)
                .fetch_optional(&mut *tx)
                .await?;
        match (written.run.kept, known) {
            (Some(label), Some(None)) => {
                sqlx::query("UPDATE runs SET kept = ? WHERE id = ?")
                    .bind(label)
                    .bind(snapshot)
                    .execute(&mut *tx)
                    .await?;
            }
            (None, Some(Some(_))) => self.write_manifest(&mut tx, snapshot).await?,
            _ => return Ok(()),
        }
        tx.commit().await?;
        Ok(())
    }

    /// Deletes several at once, in one step. Their space comes back with the next sweep.
    pub async fn delete_snapshots(&self, ids: &[i64]) -> Result<DeletedSnapshots, StoreError> {
        if ids.len() > MAX_DELETE {
            return Err(StoreError::TooManyIds);
        }
        let mut gone = Vec::new();
        let mut answer = DeletedSnapshots {
            deleted: Vec::new(),
            refused: Vec::new(),
        };
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        for &id in ids {
            if answer.deleted.contains(&id) || answer.refused.iter().any(|one| one.id == id) {
                continue;
            }
            let reason = match forget_snapshot(&mut tx, &self.lock_clock, id).await {
                Ok(()) => {
                    gone.push(id);
                    answer.deleted.push(id);
                    continue;
                }
                Err(StoreError::NoSnapshot(_)) => {
                    answer.deleted.push(id);
                    continue;
                }
                Err(StoreError::Restoring(_)) => RefusedReason::Restoring,
                Err(StoreError::Kept(_)) => RefusedReason::Kept,
                Err(StoreError::Locked { .. }) => RefusedReason::Locked,
                Err(error) => return Err(error),
            };
            answer.refused.push(RefusedDelete { id, reason });
        }
        note_deleted(&mut tx, &gone).await?;
        tx.commit().await?;
        Ok(answer)
    }
}

/// Notes that the admin deleted these backups, with the name of their device when it is one.
pub(super) async fn note_deleted(
    tx: &mut SqliteConnection,
    snapshots: &[i64],
) -> Result<(), StoreError> {
    if snapshots.is_empty() {
        return Ok(());
    }
    let mut devices: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM devices WHERE id IN
           (SELECT device_id FROM runs WHERE id IN (SELECT value FROM json_each(?)))
         LIMIT 2",
    )
    .bind(to_json(&snapshots)?)
    .fetch_all(&mut *tx)
    .await?;
    let device = devices.pop().filter(|_| devices.is_empty());
    let (deed, count) = (Deed::BackupsDeleted, Some(snapshots.len() as u64));
    note(tx, Person::Admin, deed, device.as_deref(), count, now_ms()).await?;
    Ok(())
}
