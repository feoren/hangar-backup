//! The emergency drill: five steps that show whether everything is at hand for the day it is needed,
//! and the reminder of the next one.

use hangar_backup_protocol::admin::Restore;
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::upkeep::{DrillDone, DrillSettings, DrillStatus, DrillStep};
use hangar_backup_protocol::watch::CopyStatus;
use hangar_backup_protocol::RunState;
use sqlx::{SqliteConnection, SqlitePool};

use crate::activity::note;
use crate::attempts::Attempts;
use crate::names::{name, parse};
use crate::person::Person;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How old a step may be, and what the server looks for itself.
const FRESH_MS: i64 = 30 * DAY_MS;
const STEPS: [DrillStep; 5] = [
    DrillStep::Key,
    DrillStep::Copy,
    DrillStep::Restore,
    DrillStep::Stick,
    DrillStep::Sheet,
];

#[derive(Debug, thiserror::Error)]
pub enum DrillError {
    #[error("the reminder comes every 30 to 730 days")]
    Days,
    #[error("the recovery key is a step of its own, with the key itself")]
    KeyOnly,
    #[error("the server does not find this step done")]
    NotDone,
    #[error("this is not the recovery key of this server")]
    WrongKey,
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

/// What the server knows of the steps it looks at itself.
pub struct Seen {
    pub copy: CopyStatus,
    pub restores: Vec<Restore>,
}

pub struct Drill {
    pool: SqlitePool,
    /// Wrong recovery keys alone, so they keep nobody from signing in.
    pub attempts: Attempts,
}

#[derive(sqlx::FromRow)]
struct Row {
    every_days: Option<u16>,
    since_ms: i64,
    last_ms: Option<i64>,
}

impl Row {
    async fn read(connection: &mut SqliteConnection) -> Result<Self, sqlx::Error> {
        sqlx::query_as("SELECT every_days, since_ms, last_ms FROM drill_state")
            .fetch_one(connection)
            .await
    }

    fn due_ms(&self) -> Option<i64> {
        let from = self
            .last_ms
            .map_or(self.since_ms, |last| last.max(self.since_ms));
        Some(from + i64::from(self.every_days?) * DAY_MS)
    }
}

/// What the notices say of the drill.
pub(crate) enum Due {
    Now,
    /// One was finished at this time, and the next one is not due yet.
    Finished(i64),
    NotYet,
}

pub(crate) async fn due(
    connection: &mut SqliteConnection,
    now_ms: i64,
) -> Result<Due, sqlx::Error> {
    let row = Row::read(connection).await?;
    Ok(match (row.due_ms(), row.last_ms) {
        (Some(due), _) if due <= now_ms => Due::Now,
        (Some(_), Some(last)) => Due::Finished(last),
        _ => Due::NotYet,
    })
}

impl Drill {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            attempts: Attempts::default(),
        }
    }

    pub async fn status(&self, now_ms: i64) -> Result<DrillStatus, DrillError> {
        let mut connection = self.pool.acquire().await?;
        let row = Row::read(&mut connection).await?;
        let steps = done(&mut connection, now_ms).await?;
        let skipped = steps.iter().filter(|(_, skipped)| *skipped);
        Ok(DrillStatus {
            every_days: row.every_days,
            last_at: row.last_ms.map(|ms| ms / 1000),
            due_at: row.due_ms().map(|ms| ms / 1000),
            skipped: skipped.map(|(step, _)| *step).collect(),
            done: steps.into_iter().map(|(step, _)| step).collect(),
        })
    }

    /// Turned on again, the reminder counts from now.
    pub async fn save(&self, settings: DrillSettings, now_ms: i64) -> Result<(), DrillError> {
        if settings
            .every_days
            .is_some_and(|days| !(30..=730).contains(&days))
        {
            return Err(DrillError::Days);
        }
        sqlx::query(
            "UPDATE drill_state SET every_days = ?1,
               since_ms = CASE WHEN every_days IS NULL AND ?1 IS NOT NULL THEN ?2 ELSE since_ms END",
        )
        .bind(settings.every_days)
        .bind(now_ms)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether a trial restore of any job went well not long ago.
    async fn was_tried(&self, now_ms: i64) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM trials WHERE outcome = 'good' AND finished_ms > ?)",
        )
        .bind(now_ms - FRESH_MS)
        .fetch_one(&self.pool)
        .await
    }

    /// A step somebody says is done or left out, and one of those the server looks at itself.
    pub async fn step(
        &self,
        request: DrillDone,
        seen: Seen,
        now_ms: i64,
    ) -> Result<(), DrillError> {
        let is_done = match request.step {
            DrillStep::Key => return Err(DrillError::KeyOnly),
            _ if request.skipped => true,
            DrillStep::Stick | DrillStep::Sheet => true,
            DrillStep::Copy => is_copied(&seen.copy, now_ms),
            DrillStep::Restore => {
                is_restored(&seen.restores, now_ms) || self.was_tried(now_ms).await?
            }
        };
        if !is_done {
            return Err(DrillError::NotDone);
        }
        self.tick(request.step, request.skipped, now_ms).await
    }

    /// The recovery key was typed in. `is_right` as the store has it.
    pub async fn key(&self, is_right: bool, now_ms: i64) -> Result<(), DrillError> {
        match is_right {
            true => self.tick(DrillStep::Key, false, now_ms).await,
            false => Err(DrillError::WrongKey),
        }
    }

    /// With the last of the steps the drill is finished and the next one begins empty.
    async fn tick(&self, step: DrillStep, skipped: bool, now_ms: i64) -> Result<(), DrillError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM drill_steps WHERE done_ms <= ?")
            .bind(now_ms - FRESH_MS)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT OR REPLACE INTO drill_steps (step, done_ms, skipped) VALUES (?, ?, ?)")
            .bind(name(step)?)
            .bind(now_ms)
            .bind(skipped)
            .execute(&mut *tx)
            .await?;
        if done(&mut tx, now_ms).await?.len() == STEPS.len() {
            sqlx::query("DELETE FROM drill_steps")
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE drill_state SET last_ms = ?")
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
            let deed = Deed::DrillDone;
            note(&mut tx, Person::Admin, deed, None, None, now_ms).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// The steps that still count, in their order, and whether each was passed over.
async fn done(
    connection: &mut SqliteConnection,
    now_ms: i64,
) -> Result<Vec<(DrillStep, bool)>, sqlx::Error> {
    let steps: Vec<(String, bool)> =
        sqlx::query_as("SELECT step, skipped FROM drill_steps WHERE done_ms > ?")
            .bind(now_ms - FRESH_MS)
            .fetch_all(connection)
            .await?;
    let mut steps = steps
        .iter()
        .map(|(step, skipped)| Ok((parse(step)?, *skipped)))
        .collect::<Result<Vec<(DrillStep, bool)>, sqlx::Error>>()?;
    steps.sort_by_key(|(step, _)| STEPS.iter().position(|one| one == step));
    Ok(steps)
}

fn is_copied(copy: &CopyStatus, now_ms: i64) -> bool {
    copy.settings.target.is_some()
        && copy.error.is_none()
        && copy
            .complete_at
            .is_some_and(|at| at * 1000 > now_ms - FRESH_MS)
}

fn is_restored(restores: &[Restore], now_ms: i64) -> bool {
    restores.iter().any(|restore| {
        restore.state == RunState::Succeeded && restore.ordered_at * 1000 > now_ms - FRESH_MS
    })
}
