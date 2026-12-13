//! What devices are asked to do, and what they answered. Both name files, so they are encrypted in
//! the database.

use hangar_backup_protocol::admin::{CommandStatus, RestoreRequest};
use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, Platform, RestoreOrder, RestoreTarget, MAX_RESTORE_PATHS,
};
use hangar_backup_protocol::{validate_path, BackupKind};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sqlx::{SqliteConnection, SqlitePool};

use crate::jobs::JobsError;
use crate::names::{parse, to_json};
use crate::store::{shortened, Report, Seal};

/// An order nobody took for so long is withdrawn: a device that comes back after weeks should not
/// start what somebody wanted then. One the device works on lives as long as the device says so.
pub const COMMAND_LIFE_MS: i64 = 24 * 60 * 60 * 1000;
/// Answered commands stay this long for the interface to ask about.
const ANSWER_LIFE_MS: i64 = 7 * COMMAND_LIFE_MS;
/// Open orders to restore per device.
const MAX_RESTORES: usize = 50;
/// Handed out with one poll.
const MAX_HANDED_OUT: usize = 100;
/// Of a sealed action or result. Larger ones never get in.
const MAX_SEALED_BYTES: usize = 128 * 1024 * 1024;

pub struct Commands {
    pool: SqlitePool,
    seal: Seal,
}

/// What a sealed text in the database is. Part of the encryption, so none can take the place of
/// another one.
#[derive(Clone, Copy)]
enum Part {
    Action,
    Result,
}

impl Part {
    fn context(self, command: i64) -> Vec<u8> {
        let part = match self {
            Self::Action => b'a',
            Self::Result => b'r',
        };
        [&[part], command.to_be_bytes().as_slice()].concat()
    }
}

impl Commands {
    pub fn new(pool: SqlitePool, seal: Seal) -> Self {
        Self { pool, seal }
    }

    fn lock(&self, part: Part, id: i64, value: &impl Serialize) -> Result<Vec<u8>, JobsError> {
        let plain = to_json(value)?;
        Ok(self.seal.seal(&part.context(id), plain.as_bytes())?)
    }

    fn unlock<T: DeserializeOwned>(
        &self,
        part: Part,
        id: i64,
        sealed: &[u8],
    ) -> Result<T, JobsError> {
        self.seal
            .open(&part.context(id), sealed, MAX_SEALED_BYTES)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .ok_or(JobsError::Damaged(id))
    }

    /// Orders a run. The same order still waiting for the device counts for this one.
    pub async fn order_run(
        &self,
        job: i64,
        kind: BackupKind,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let device: i64 = sqlx::query_scalar("SELECT device_id FROM jobs WHERE id = ?")
            .bind(job)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(JobsError::Unknown)?;
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE job_id = ? AND state = 'running')",
        )
        .bind(job)
        .fetch_one(&mut *tx)
        .await?;
        if running {
            return Err(JobsError::Running);
        }
        let action = Action::RunJob { job_id: job, kind };
        let status = self.order(&mut tx, device, &action, now_ms).await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Orders a restore, to the device the snapshot is from or to another one.
    pub async fn order_restore(
        &self,
        snapshot: i64,
        request: RestoreRequest,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        if request.paths.len() > MAX_RESTORE_PATHS {
            return Err(JobsError::Paths);
        }
        for path in &request.paths {
            validate_path(path).map_err(|_| JobsError::Paths)?;
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let source: Option<(i64, String)> = sqlx::query_as(
            "SELECT device_id, platform FROM runs JOIN devices ON devices.id = device_id
             WHERE runs.id = ? AND has_snapshot = 1",
        )
        .bind(snapshot)
        .fetch_optional(&mut *tx)
        .await?;
        let (source, platform) = source.ok_or(JobsError::Unknown)?;
        let platform: Platform = parse(&platform)?;
        let device = request.device_id.unwrap_or(source);
        let target: Option<String> =
            sqlx::query_scalar("SELECT platform FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *tx)
                .await?;
        let target: Platform = parse(&target.ok_or(JobsError::Unknown)?)?;
        match &request.target {
            // `/home/me` is no place on Windows.
            RestoreTarget::Original if target != platform => return Err(JobsError::Platform),
            RestoreTarget::Original => {}
            RestoreTarget::Folder { path } => {
                if validate_path(path).is_err() || !is_path_of(target, path) {
                    return Err(JobsError::Target);
                }
            }
        }
        let action = Action::Restore(RestoreOrder {
            snapshot_id: snapshot,
            paths: request.paths,
            target: request.target,
            existing: request.existing,
            platform,
            same_device: device == source,
        });
        let status = self.order(&mut tx, device, &action, now_ms).await?;
        tx.commit().await?;
        Ok(status)
    }

    async fn order(
        &self,
        tx: &mut SqliteConnection,
        device: i64,
        action: &Action,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        let open = self.open(tx, device, &[], usize::MAX).await?;
        if let Some(same) = open.iter().find(|command| command.action == *action) {
            return Ok(CommandStatus {
                id: same.id,
                result: None,
            });
        }
        let snapshot = match action {
            Action::Restore(order) => Some(order.snapshot_id),
            _ => None,
        };
        let restores = open
            .iter()
            .filter(|command| matches!(command.action, Action::Restore(_)))
            .count();
        if snapshot.is_some() && restores >= MAX_RESTORES {
            return Err(JobsError::TooMany);
        }
        // The id is part of the encryption, so the row comes first.
        let id = sqlx::query(
            "INSERT INTO commands (device_id, action, snapshot_id, created_ms)
             VALUES (?, x'', ?, ?)",
        )
        .bind(device)
        .bind(snapshot)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        sqlx::query("UPDATE commands SET action = ? WHERE id = ?")
            .bind(self.lock(Part::Action, id, action)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        Ok(CommandStatus { id, result: None })
    }

    /// The commands a device has not answered, without those it works on already.
    async fn open(
        &self,
        connection: &mut SqliteConnection,
        device: i64,
        working: &[i64],
        limit: usize,
    ) -> Result<Vec<Command>, JobsError> {
        let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT id, action FROM commands WHERE device_id = ? AND result IS NULL ORDER BY id",
        )
        .bind(device)
        .fetch_all(connection)
        .await?;
        rows.into_iter()
            .filter(|(id, _)| !working.contains(id))
            .take(limit)
            .map(|(id, action)| {
                Ok(Command {
                    id,
                    action: self.unlock(Part::Action, id, &action)?,
                })
            })
            .collect()
    }

    /// What a poll hands out.
    pub async fn for_device(
        &self,
        connection: &mut SqliteConnection,
        device: i64,
        working: &[i64],
    ) -> Result<Vec<Command>, JobsError> {
        self.open(connection, device, working, MAX_HANDED_OUT).await
    }

    /// Notes that a device still works on these.
    pub async fn sign(&self, device: i64, working: &[i64], now_ms: i64) -> Result<(), JobsError> {
        for id in working {
            sqlx::query(
                "UPDATE commands SET sign_ms = ? WHERE id = ? AND device_id = ? AND result IS NULL",
            )
            .bind(now_ms)
            .bind(id)
            .bind(device)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// The restore a device was asked for, until it has answered: what it may read of a snapshot.
    pub async fn restore(&self, device: i64, command: i64) -> Result<RestoreOrder, JobsError> {
        let action: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT action FROM commands WHERE id = ? AND device_id = ? AND result IS NULL",
        )
        .bind(command)
        .bind(device)
        .fetch_optional(&self.pool)
        .await?;
        match self.unlock(Part::Action, command, &action.ok_or(JobsError::Over)?)? {
            Action::Restore(order) => Ok(order),
            Action::RunJob { .. } | Action::Browse { .. } => Err(JobsError::Over),
        }
    }

    pub async fn status(&self, id: i64) -> Result<CommandStatus, JobsError> {
        let result: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT result FROM commands WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?
                .ok_or(JobsError::Unknown)?;
        Ok(CommandStatus {
            id,
            result: result
                .map(|sealed| self.unlock(Part::Result, id, &sealed))
                .transpose()?,
        })
    }

    /// Takes a command back. A device in the middle of a restore notices with its next request.
    pub async fn cancel(&self, id: i64, now_ms: i64) -> Result<(), JobsError> {
        let withdrawn = failed("withdrawn by the admin");
        match self.close(id, &withdrawn, now_ms).await? {
            true => Ok(()),
            // Says that it is unknown when it is.
            false => self.status(id).await.and(Err(JobsError::Over)),
        }
    }

    /// Withdraws orders nobody took, and forgets old answers.
    pub async fn tidy(&self, now_ms: i64) -> Result<(), JobsError> {
        let silent: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM commands WHERE result IS NULL AND COALESCE(sign_ms, created_ms) <= ?",
        )
        .bind(now_ms - COMMAND_LIFE_MS)
        .fetch_all(&self.pool)
        .await?;
        let withdrawn = failed("the device did not answer");
        for id in silent {
            self.close(id, &withdrawn, now_ms).await?;
        }
        sqlx::query("DELETE FROM commands WHERE answered_ms <= ?")
            .bind(now_ms - ANSWER_LIFE_MS)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The first answer counts; a repeated one is fine.
    pub async fn answer(
        &self,
        device: i64,
        command: i64,
        result: CommandResult,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let action: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT action FROM commands WHERE id = ? AND device_id = ?")
                .bind(command)
                .bind(device)
                .fetch_optional(&self.pool)
                .await?;
        let action = action.ok_or(JobsError::Unknown)?;
        if !answers(&result, &self.unlock(Part::Action, command, &action)?) {
            return Err(JobsError::Answer);
        }
        self.close(command, &cut(result), now_ms).await.map(drop)
    }

    /// `false` when there is a result already.
    async fn close(&self, id: i64, result: &CommandResult, now_ms: i64) -> Result<bool, JobsError> {
        let closed = sqlx::query(
            "UPDATE commands SET result = ?, answered_ms = ? WHERE id = ? AND result IS NULL",
        )
        .bind(self.lock(Part::Result, id, result)?)
        .bind(now_ms)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(closed.rows_affected() == 1)
    }
}

fn failed(message: &str) -> CommandResult {
    CommandResult::Failed {
        message: message.into(),
    }
}

/// Whether a result is one this command can have.
fn answers(result: &CommandResult, action: &Action) -> bool {
    match result {
        CommandResult::Done => matches!(action, Action::RunJob { .. }),
        CommandResult::Restored { .. } => matches!(action, Action::Restore(_)),
        CommandResult::Browsed { .. } => matches!(action, Action::Browse { .. }),
        CommandResult::Failed { .. } => true,
    }
}

/// The lengths are the device's, so they are cut here.
fn cut(result: CommandResult) -> CommandResult {
    match result {
        CommandResult::Restored {
            files,
            bytes,
            kept,
            failed,
            warnings,
        } => CommandResult::Restored {
            files,
            bytes,
            kept,
            failed,
            warnings: Report::new(warnings, None).warnings,
        },
        CommandResult::Failed { message } => CommandResult::Failed {
            message: shortened(&message),
        },
        other @ (CommandResult::Done | CommandResult::Browsed { .. }) => other,
    }
}

/// Whether an absolute path has the form of this platform: a drive or a share on Windows.
fn is_path_of(platform: Platform, path: &str) -> bool {
    let windows = !path.starts_with('/') || path.starts_with("//");
    windows == (platform == Platform::Windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_belongs_to_one_kind_of_platform() {
        for (path, windows) in [
            ("C:", true),
            ("D:/a", true),
            ("//nas/x", true),
            ("/a", false),
        ] {
            assert_eq!(is_path_of(Platform::Windows, path), windows, "{path}");
            assert_eq!(is_path_of(Platform::Linux, path), !windows, "{path}");
            assert_eq!(is_path_of(Platform::Macos, path), !windows, "{path}");
        }
    }
}
