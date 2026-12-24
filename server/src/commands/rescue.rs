//! What boot sticks read: one row for each image, beside the orders of the devices. It is the entry in
//! the history of restores, and while it is open nothing deletes the image. No device is handed it.

use hangar_backup_protocol::agent::{Action, CommandResult, ImageRestoreOrder};
use hangar_backup_protocol::disk::{DiskId, RescueOutcome, RescueResult, RESCUE_SESSION_MS};
use hangar_backup_protocol::people::Deed;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{cut, failed, locked, Commands, Part};
use crate::activity::{device_name, note_stick};
use crate::jobs::JobsError;
use crate::rescue::Stick;
use crate::store::{Seal, Store};

/// Images one session can begin to read. Each is a row that stays for days.
const MAX_READ: i64 = 100;
/// A stick asks for several chunks a second, and none of them should have to write.
const SIGN_EVERY_MS: i64 = 60 * 1000;

/// What is kept, sealed, of how a restore went. Only a boot stick names a disk.
#[derive(Serialize, Deserialize)]
pub(super) struct StickResult {
    #[serde(flatten)]
    pub result: CommandResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskId>,
}

impl From<CommandResult> for StickResult {
    fn from(result: CommandResult) -> Self {
        Self { result, disk: None }
    }
}

/// Ends what sticks read, for whoever takes all their accesses away without [`Commands`].
pub(crate) struct StickRows(Seal);

impl StickRows {
    pub fn of(store: &Store) -> Self {
        Self(store.seal(super::PURPOSE))
    }

    pub async fn cancel_all(
        &self,
        tx: &mut SqliteConnection,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        cancel_sticks(tx, &self.0, None, now_ms).await
    }
}

impl Commands {
    /// Before a page of the block list goes out: begins to read the image, or goes on with it.
    /// [`JobsError::Unknown`] when it is not an image of this computer.
    pub(crate) async fn stick_reads(
        &self,
        stick: Stick,
        snapshot: i64,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        if self.stick_still_reads(stick, snapshot, now_ms).await? {
            return Ok(());
        }
        // In one with the check: afterwards the image cannot go any more.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let readable: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs JOIN jobs ON jobs.id = job_id
               WHERE runs.id = ?1 AND runs.device_id = ?2 AND has_snapshot = 1
                 AND json_type(settings, '$.image') IS NOT NULL)
             AND EXISTS (SELECT 1 FROM rescue_sessions WHERE id = ?3 AND device_id = ?2)",
        )
        .bind(snapshot)
        .bind(stick.device)
        .bind(stick.session)
        .fetch_one(&mut *tx)
        .await?;
        if !readable {
            return Err(JobsError::Unknown);
        }
        let (open, read): (bool, i64) = sqlx::query_as(
            "SELECT COALESCE(MAX(snapshot_id = ? AND result IS NULL), 0), COUNT(*)
             FROM commands WHERE rescue_session = ?",
        )
        .bind(snapshot)
        .bind(stick.session)
        .fetch_one(&mut *tx)
        .await?;
        if open {
            // Another request of the stick was faster.
            return Ok(());
        }
        if read >= MAX_READ {
            return Err(JobsError::TooMany);
        }
        let id = sqlx::query(
            "INSERT INTO commands
               (device_id, action, snapshot_id, trial, created_ms, sign_ms, rescue_session)
             VALUES (?1, x'', ?2, 0, ?3, ?3, ?4)",
        )
        .bind(stick.device)
        .bind(snapshot)
        .bind(now_ms)
        .bind(stick.session)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        // Nobody carries it out. It is there because every open row has an order that can be read.
        let order = Action::RestoreImage(ImageRestoreOrder {
            snapshot_id: snapshot,
            target: String::new(),
            overwrite: true,
            disk: None,
        });
        sqlx::query("UPDATE commands SET action = ? WHERE id = ?")
            .bind(self.lock(Part::Action, id, &order)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let about = device_name(&mut tx, stick.device).await?;
        note_stick(&mut tx, Deed::RescueRead, about.as_deref(), None, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Whether the stick has begun to read the image and is not through with it.
    pub(crate) async fn stick_still_reads(
        &self,
        stick: Stick,
        snapshot: i64,
        now_ms: i64,
    ) -> Result<bool, JobsError> {
        let open: Option<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT id, sign_ms FROM commands
             WHERE device_id = ? AND snapshot_id = ? AND rescue_session = ? AND result IS NULL
               AND EXISTS (SELECT 1 FROM rescue_sessions WHERE id = rescue_session)",
        )
        .bind(stick.device)
        .bind(snapshot)
        .bind(stick.session)
        .fetch_optional(&self.pool)
        .await?;
        let Some((id, sign_ms)) = open else {
            return Ok(false);
        };
        // Also when the clock went back.
        if sign_ms.is_none_or(|sign_ms| (now_ms - sign_ms).abs() >= SIGN_EVERY_MS) {
            sqlx::query("UPDATE commands SET sign_ms = ? WHERE id = ? AND result IS NULL")
                .bind(now_ms)
                .bind(id)
                .execute(&self.pool)
                .await?;
            // A large disk takes more than a day: who reads it keeps the access, up to its end.
            sqlx::query(
                "UPDATE rescue_sessions SET expires_ms = MAX(expires_ms, MIN(?1, ends_ms))
                 WHERE id = ?2 AND expires_ms > ?3",
            )
            .bind(now_ms + RESCUE_SESSION_MS)
            .bind(stick.session)
            .bind(now_ms)
            .execute(&self.pool)
            .await?;
        }
        Ok(true)
    }

    /// How writing the image back went. The first word counts, a repeated one is fine, and
    /// [`JobsError::Over`] is for an image the stick never read.
    pub(crate) async fn stick_result(
        &self,
        stick: Stick,
        snapshot: i64,
        said: RescueResult,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let (result, deed) = match said.outcome {
            RescueOutcome::Restored { bytes } => {
                let result = CommandResult::Restored {
                    files: 1,
                    bytes,
                    kept: 0,
                    failed: 0,
                    warnings: Vec::new(),
                };
                (result, Deed::RescueRestored)
            }
            RescueOutcome::Failed { message, reason } => {
                let result = CommandResult::Failed {
                    message,
                    reason,
                    warnings: Vec::new(),
                };
                (cut(result), Deed::RescueFailed)
            }
        };
        let result = StickResult {
            result,
            disk: Some(said.disk),
        };
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let last: Option<(i64, bool)> = sqlx::query_as(
            "SELECT id, result IS NOT NULL FROM commands
             WHERE rescue_session = ? AND snapshot_id = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(stick.session)
        .bind(snapshot)
        .fetch_optional(&mut *tx)
        .await?;
        let (id, over) = last.ok_or(JobsError::Over)?;
        if !over {
            close_stick(&mut tx, &self.seal, id, &result, now_ms).await?;
            let about = device_name(&mut tx, stick.device).await?;
            note_stick(&mut tx, deed, about.as_deref(), None, now_ms).await?;
            tx.commit().await?;
        }
        Ok(())
    }

    /// Ends what the sticks of a device were reading, together with their session.
    pub(crate) async fn end_sticks(
        &self,
        tx: &mut SqliteConnection,
        device: i64,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        cancel_sticks(tx, &self.seal, Some(device), now_ms).await
    }

    /// The same for all whose session is over, and nobody said how it went.
    pub(crate) async fn end_lost_sticks(
        &self,
        tx: &mut SqliteConnection,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let lost: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM commands
             WHERE rescue_session IS NOT NULL AND result IS NULL
               AND rescue_session NOT IN (SELECT id FROM rescue_sessions)",
        )
        .fetch_all(&mut *tx)
        .await?;
        let result = failed("the access of the boot stick ended before it was through").into();
        for id in lost {
            close_stick(tx, &self.seal, id, &result, now_ms).await?;
        }
        Ok(())
    }

    /// The device whose image a stick read with this row; `None` for an order.
    pub(crate) async fn device_of_stick(&self, id: i64) -> Result<Option<i64>, JobsError> {
        Ok(sqlx::query_scalar(
            "SELECT device_id FROM commands WHERE id = ? AND rescue_session IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }
}

/// Of one device, or of all.
async fn cancel_sticks(
    tx: &mut SqliteConnection,
    seal: &Seal,
    device: Option<i64>,
    now_ms: i64,
) -> Result<(), JobsError> {
    let open: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM commands
         WHERE (?1 IS NULL OR device_id = ?1) AND rescue_session IS NOT NULL AND result IS NULL",
    )
    .bind(device)
    .fetch_all(&mut *tx)
    .await?;
    for id in open {
        close_stick(tx, seal, id, &CommandResult::Cancelled.into(), now_ms).await?;
    }
    Ok(())
}

async fn close_stick(
    tx: &mut SqliteConnection,
    seal: &Seal,
    id: i64,
    result: &StickResult,
    now_ms: i64,
) -> Result<(), JobsError> {
    sqlx::query(
        "UPDATE commands SET result = ?, answered_ms = ?, action = x''
         WHERE id = ? AND result IS NULL",
    )
    .bind(locked(seal, Part::Result, id, result)?)
    .bind(now_ms)
    .bind(id)
    .execute(tx)
    .await?;
    Ok(())
}
