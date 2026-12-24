//! Orders to replace the agent of a device with a newer one (ADR 0007). Which one there is, and whether
//! it is newer, [`crate::agents`] says; whether it is a good one, only the device does.

use std::collections::HashMap;

use hangar_backup_protocol::admin::CommandStatus;
use hangar_backup_protocol::agent::{Action, CommandResult, FEATURE_UPDATE};
use hangar_backup_protocol::ease::UpdateOrder;

use super::{Commands, Part};
use crate::devices::has_feature;
use crate::jobs::JobsError;
use crate::person::Person;

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    device_id: i64,
    updates_to: String,
    result: Option<Vec<u8>>,
    answered_ms: Option<i64>,
}

impl Commands {
    /// Orders the update of a device to `version`. The open order counts for this one, unless it was
    /// not handed out yet and the server has another version by now.
    pub async fn order_update(
        &self,
        device: i64,
        version: &str,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        let open: Option<(i64, String)> = sqlx::query_as(
            "SELECT id, updates_to FROM commands
             WHERE device_id = ? AND updates_to IS NOT NULL AND result IS NULL
             ORDER BY id DESC LIMIT 1",
        )
        .bind(device)
        .fetch_optional(&self.pool)
        .await?;
        if let Some((id, ordered)) = open {
            if ordered == version {
                return Ok(CommandStatus { id, result: None });
            }
            match self.cancel(id, now_ms).await {
                // Answered just now.
                Ok(()) | Err(JobsError::Over) => {}
                Err(JobsError::Handed) => return Ok(CommandStatus { id, result: None }),
                Err(error) => return Err(error),
            }
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let features: Option<String> =
            sqlx::query_scalar("SELECT features FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *tx)
                .await?;
        if !has_feature(&features.ok_or(JobsError::Unknown)?, FEATURE_UPDATE) {
            return Err(JobsError::Unsupported);
        }
        let version = version.to_owned();
        let action = Action::UpdateAgent { version };
        let status = self
            .order(&mut tx, Person::Admin, device, &action, now_ms)
            .await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Notes that an order to replace the agent is on its way. `false` when it is over by now, and
    /// must not go out. An answer to a poll that gets lost leaves it handed out: it goes out again
    /// with the next one, until the new agent answers.
    pub(super) async fn hand_out(&self, id: i64, now_ms: i64) -> Result<bool, JobsError> {
        let handed = sqlx::query(
            "UPDATE commands SET handed_ms = COALESCE(handed_ms, ?) WHERE id = ? AND result IS NULL",
        )
        .bind(now_ms)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(handed.rows_affected() > 0)
    }

    /// The last order of each device, with the version it is for, while it is open or when it
    /// failed.
    pub async fn updates(&self) -> Result<HashMap<i64, (String, UpdateOrder)>, JobsError> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, device_id, updates_to, result, answered_ms FROM commands
             WHERE id IN (SELECT MAX(id) FROM commands WHERE updates_to IS NOT NULL
                          GROUP BY device_id)",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let order = match &row.result {
                    None => UpdateOrder::Waiting,
                    Some(sealed) => match self.unlock(Part::Result, row.id, sealed) {
                        Ok(CommandResult::Failed { reason, .. }) => UpdateOrder::Failed {
                            at_ms: row.answered_ms.unwrap_or_default(),
                            reason,
                        },
                        _ => return None,
                    },
                };
                Some((row.device_id, (row.updates_to, order)))
            })
            .collect())
    }
}
