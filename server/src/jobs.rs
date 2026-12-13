//! Jobs, the commands that go to the devices, and the history of runs.

use hangar_backup_protocol::admin::{CommandStatus, Run};
use hangar_backup_protocol::agent::{Action, AgentConfig, Command, CommandResult};
use hangar_backup_protocol::{BackupKind, Job, JobError, JobSettings};
use sqlx::SqlitePool;

use crate::names::{from_json, parse, to_json};

/// An order nobody took for so long is withdrawn: a device that comes back after weeks should not
/// start what somebody wanted then.
pub const COMMAND_LIFE_MS: i64 = 24 * 60 * 60 * 1000;
/// Answered commands stay this long for the interface to ask about.
const ANSWER_LIFE_MS: i64 = 7 * COMMAND_LIFE_MS;
const MAX_RUNS: u32 = 200;

#[derive(Debug, thiserror::Error)]
pub enum JobsError {
    #[error(transparent)]
    Settings(#[from] JobError),
    #[error("there is no such device, job, run or command")]
    Unknown,
    #[error("the job is already running")]
    Running,
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct Jobs {
    pool: SqlitePool,
}

/// Which runs to list, newest first.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunFilter {
    pub device: Option<i64>,
    pub job: Option<i64>,
    /// Only runs with a smaller id, for the next page.
    pub before: Option<i64>,
    pub limit: Option<u32>,
}

#[derive(sqlx::FromRow)]
struct RunRow {
    id: i64,
    job_id: i64,
    job_name: String,
    device_id: i64,
    device_name: String,
    kind: String,
    started_by: String,
    state: String,
    started_ms: i64,
    finished_ms: Option<i64>,
    stats: String,
    has_snapshot: bool,
}

impl Jobs {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn list(&self) -> Result<Vec<Job>, JobsError> {
        let rows: Vec<(i64, i64, String)> =
            sqlx::query_as("SELECT id, device_id, settings FROM jobs ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        rows.into_iter().map(job).collect()
    }

    pub async fn create(&self, device: i64, settings: JobSettings) -> Result<Job, JobsError> {
        settings.validate()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !raise_revision(&mut tx, device).await? {
            return Err(JobsError::Unknown);
        }
        let id = sqlx::query("INSERT INTO jobs (device_id, settings) VALUES (?, ?)")
            .bind(device)
            .bind(to_json(&settings)?)
            .execute(&mut *tx)
            .await?
            .last_insert_rowid();
        tx.commit().await?;
        Ok(Job {
            id,
            device_id: device,
            settings,
        })
    }

    pub async fn change(&self, id: i64, settings: &JobSettings) -> Result<(), JobsError> {
        settings.validate()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let device: i64 =
            sqlx::query_scalar("UPDATE jobs SET settings = ? WHERE id = ? RETURNING device_id")
                .bind(to_json(settings)?)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(JobsError::Unknown)?;
        raise_revision(&mut tx, device).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Takes its runs and snapshots along. Their space comes back with the next sweep.
    pub async fn remove(&self, id: i64) -> Result<(), JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let device: i64 = sqlx::query_scalar("DELETE FROM jobs WHERE id = ? RETURNING device_id")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(JobsError::Unknown)?;
        raise_revision(&mut tx, device).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Orders a run. The same order still waiting for the device counts for this one.
    pub async fn order_run(
        &self,
        job: i64,
        kind: BackupKind,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        let action = to_json(&Action::RunJob { job_id: job, kind })?;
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
        let waiting: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM commands WHERE device_id = ? AND result IS NULL AND action = ?",
        )
        .bind(device)
        .bind(&action)
        .fetch_optional(&mut *tx)
        .await?;
        let id = match waiting {
            Some(id) => id,
            None => {
                sqlx::query("INSERT INTO commands (device_id, action, created_ms) VALUES (?, ?, ?)")
                    .bind(device)
                    .bind(&action)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?
                    .last_insert_rowid()
            }
        };
        tx.commit().await?;
        Ok(CommandStatus { id, result: None })
    }

    pub async fn command(&self, id: i64) -> Result<CommandStatus, JobsError> {
        let result: Option<String> = sqlx::query_scalar("SELECT result FROM commands WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or(JobsError::Unknown)?;
        Ok(CommandStatus {
            id,
            result: result.map(|text| from_json(&text)).transpose()?,
        })
    }

    /// Withdraws orders nobody took, and forgets old answers.
    pub async fn tidy_commands(&self, now_ms: i64) -> Result<(), JobsError> {
        let withdrawn = CommandResult::Failed {
            message: "the device did not answer".into(),
        };
        sqlx::query("UPDATE commands SET result = ? WHERE result IS NULL AND created_ms <= ?")
            .bind(to_json(&withdrawn)?)
            .bind(now_ms - COMMAND_LIFE_MS)
            .execute(&self.pool)
            .await?;
        sqlx::query("DELETE FROM commands WHERE created_ms <= ?")
            .bind(now_ms - ANSWER_LIFE_MS)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The jobs of a device when it has another revision, and its open commands. `None` when the
    /// device is gone.
    pub async fn news(
        &self,
        device: i64,
        revision: i64,
    ) -> Result<Option<(Option<AgentConfig>, Vec<Command>)>, JobsError> {
        // One transaction, so revision and jobs belong together.
        let mut tx = self.pool.begin().await?;
        let current: Option<i64> =
            sqlx::query_scalar("SELECT config_revision FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(current) = current else {
            return Ok(None);
        };
        let config = if current == revision {
            None
        } else {
            let rows: Vec<(i64, i64, String)> = sqlx::query_as(
                "SELECT id, device_id, settings FROM jobs WHERE device_id = ? ORDER BY id",
            )
            .bind(device)
            .fetch_all(&mut *tx)
            .await?;
            Some(AgentConfig {
                revision: current,
                jobs: rows.into_iter().map(job).collect::<Result<_, _>>()?,
            })
        };
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, action FROM commands WHERE device_id = ? AND result IS NULL
             ORDER BY id LIMIT 100",
        )
        .bind(device)
        .fetch_all(&mut *tx)
        .await?;
        let commands = rows
            .into_iter()
            .map(|(id, action)| {
                Ok(Command {
                    id,
                    action: from_json(&action)?,
                })
            })
            .collect::<Result<_, JobsError>>()?;
        Ok(Some((config, commands)))
    }

    /// The first answer counts; a repeated one is fine.
    pub async fn answer(
        &self,
        device: i64,
        command: i64,
        result: &CommandResult,
    ) -> Result<(), JobsError> {
        let found = sqlx::query(
            "UPDATE commands SET result = COALESCE(result, ?) WHERE id = ? AND device_id = ?",
        )
        .bind(to_json(result)?)
        .bind(command)
        .bind(device)
        .execute(&self.pool)
        .await?
        .rows_affected();
        (found == 1).then_some(()).ok_or(JobsError::Unknown)
    }

    pub async fn runs(&self, filter: RunFilter) -> Result<Vec<Run>, JobsError> {
        let rows: Vec<RunRow> = sqlx::query_as(
            "SELECT runs.id, job_id, json_extract(settings, '$.name') AS job_name,
                    runs.device_id, devices.name AS device_name, kind, started_by, state,
                    started_ms, finished_ms, stats, has_snapshot
             FROM runs JOIN jobs ON jobs.id = job_id JOIN devices ON devices.id = runs.device_id
             WHERE (?1 IS NULL OR runs.device_id = ?1) AND (?2 IS NULL OR job_id = ?2)
               AND (?3 IS NULL OR runs.id < ?3)
             ORDER BY runs.id DESC LIMIT ?4",
        )
        .bind(filter.device)
        .bind(filter.job)
        .bind(filter.before)
        .bind(filter.limit.unwrap_or(50).clamp(1, MAX_RUNS))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RunRow::run).collect()
    }

    pub async fn run(&self, id: i64) -> Result<Run, JobsError> {
        let filter = RunFilter {
            before: Some(id.saturating_add(1)),
            limit: Some(1),
            ..RunFilter::default()
        };
        let newest = self.runs(filter).await?.pop();
        newest.filter(|run| run.id == id).ok_or(JobsError::Unknown)
    }
}

/// `false` when there is no such device.
async fn raise_revision(tx: &mut sqlx::SqliteConnection, device: i64) -> Result<bool, sqlx::Error> {
    let changed =
        sqlx::query("UPDATE devices SET config_revision = config_revision + 1 WHERE id = ?")
            .bind(device)
            .execute(tx)
            .await?
            .rows_affected();
    Ok(changed == 1)
}

fn job((id, device_id, settings): (i64, i64, String)) -> Result<Job, JobsError> {
    Ok(Job {
        id,
        device_id,
        settings: from_json(&settings)?,
    })
}

impl RunRow {
    fn run(self) -> Result<Run, JobsError> {
        Ok(Run {
            id: self.id,
            job_id: self.job_id,
            job_name: self.job_name,
            device_id: self.device_id,
            device_name: self.device_name,
            kind: parse(&self.kind)?,
            trigger: parse(&self.started_by)?,
            state: parse(&self.state)?,
            started_at: self.started_ms / 1000,
            finished_at: self.finished_ms.map(|ms| ms / 1000),
            stats: match self.stats.as_str() {
                "{}" => Default::default(),
                text => from_json(text)?,
            },
            current_path: None,
            message: None,
            restorable: self.has_snapshot,
        })
    }
}
