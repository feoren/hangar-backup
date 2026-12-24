//! Devices and the invites that connect them.

use hangar_backup_protocol::admin::Device;
use hangar_backup_protocol::agent::{
    DeviceLimits, DeviceToken, EnrollRequest, EnrollResponse, FEATURE_DRIVES, FEATURE_FOLDERS,
    FEATURE_HOOKS, FEATURE_IMAGE, FEATURE_KEEP_BOTH, FEATURE_LIMITS, FEATURE_MOVED, FEATURE_TRIAL,
};
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::names;
use crate::secret::{self, NoRandomness};

pub const INVITE_LIFE_MS: i64 = 60 * 60 * 1000;
/// An agent asks at least twice a minute; without a word for longer it counts as offline.
pub const ONLINE_MS: i64 = 60 * 1000;
const MAX_VERSION_CHARS: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("the invite is wrong, used or expired")]
    Invite,
    #[error("the name must have 1 to 100 characters")]
    Name,
    #[error("a version must have 1 to {MAX_VERSION_CHARS} characters")]
    Version,
    #[error("there is no such device")]
    Unknown,
    #[error("the limit for sending is 64 to 10,000,000 KiB per second")]
    Limits,
    #[error("the agent of that device cannot do this yet")]
    Unsupported,
    #[error("another device is restoring a backup of this one")]
    Restoring,
    #[error("the device token is not valid")]
    Token,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct Devices {
    pool: SqlitePool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    name: String,
    platform: String,
    os_version: String,
    agent_version: String,
    enrolled_ms: i64,
    last_seen_ms: Option<i64>,
    features: String,
    limits: String,
}

impl Devices {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// A code that connects one device, and when it expires (milliseconds).
    pub async fn invite(&self, now_ms: i64) -> Result<(Zeroizing<String>, i64), DeviceError> {
        let code = secret::token()?;
        let expires_ms = now_ms + INVITE_LIFE_MS;
        sqlx::query("DELETE FROM invites WHERE expires_ms <= ?")
            .bind(now_ms)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO invites (code_hash, expires_ms) VALUES (?, ?)")
            .bind(secret::hash(&code).as_slice())
            .bind(expires_ms)
            .execute(&self.pool)
            .await?;
        Ok((code, expires_ms))
    }

    /// Uses the invite up and adds the device, both or neither.
    pub async fn enroll(
        &self,
        request: &EnrollRequest,
        now_ms: i64,
    ) -> Result<EnrollResponse, DeviceError> {
        let name = checked_name(&request.name)?;
        check_version(&request.os_version)?;
        check_version(&request.agent_version)?;
        let token = secret::token()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let used = sqlx::query("DELETE FROM invites WHERE code_hash = ? AND expires_ms > ?")
            .bind(secret::hash(&request.code).as_slice())
            .bind(now_ms)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if used == 0 {
            return Err(DeviceError::Invite);
        }
        let device_id = sqlx::query(
            "INSERT INTO devices
             (name, platform, os_version, agent_version, token_hash, enrolled_ms)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(name)
        .bind(names::name(request.platform)?)
        .bind(&request.os_version)
        .bind(&request.agent_version)
        .bind(secret::hash(&token).as_slice())
        .bind(now_ms)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        tx.commit().await?;
        Ok(EnrollResponse {
            device_id,
            token: DeviceToken(token.to_string()),
        })
    }

    /// The device a token belongs to.
    pub async fn authenticate(&self, token: &str) -> Result<i64, DeviceError> {
        sqlx::query_scalar("SELECT id FROM devices WHERE token_hash = ?")
            .bind(secret::hash(token).as_slice())
            .fetch_optional(&self.pool)
            .await?
            .ok_or(DeviceError::Token)
    }

    /// Notes a sign of life. `features` is what the agent says it can do; only the ones this
    /// server knows are kept.
    pub async fn seen(
        &self,
        id: i64,
        agent_version: &str,
        features: &str,
        now_ms: i64,
    ) -> Result<(), DeviceError> {
        check_version(agent_version)?;
        let known: Vec<&str> = features
            .split(',')
            .filter(|feature| KNOWN_FEATURES.contains(feature))
            .collect();
        // An agent that gains a feature must be told of the jobs it was not given before, and of the
        // limits an older version did not understand.
        sqlx::query(
            "UPDATE devices SET last_seen_ms = ?1, agent_version = ?2, features = ?3,
               config_revision = config_revision + (features <> ?3 AND (limits <> '{}' OR EXISTS
                 (SELECT 1 FROM jobs WHERE device_id = devices.id
                  AND COALESCE(json_type(settings, '$.image'),
                               json_type(settings, '$.hooks'),
                               json_type(settings, '$.on_connect')) IS NOT NULL)))
             WHERE id = ?4",
        )
        .bind(now_ms)
        .bind(agent_version)
        .bind(known.join(","))
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list(&self, now_ms: i64) -> Result<Vec<Device>, DeviceError> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, name, platform, os_version, agent_version, enrolled_ms, last_seen_ms,
                    features, limits
             FROM devices ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(|row| row.device(now_ms)).collect()
    }

    pub async fn rename(&self, id: i64, name: &str) -> Result<(), DeviceError> {
        let changed = sqlx::query("UPDATE devices SET name = ? WHERE id = ?")
            .bind(checked_name(name)?)
            .bind(id)
            .execute(&self.pool)
            .await?
            .rows_affected();
        (changed == 1).then_some(()).ok_or(DeviceError::Unknown)
    }

    /// The agent hears of it with its next poll.
    pub async fn set_limits(&self, id: i64, limits: &DeviceLimits) -> Result<(), DeviceError> {
        if !limits.is_valid() {
            return Err(DeviceError::Limits);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let features: Option<String> =
            sqlx::query_scalar("SELECT features FROM devices WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        if !has_feature(&features.ok_or(DeviceError::Unknown)?, FEATURE_LIMITS) {
            return Err(DeviceError::Unsupported);
        }
        sqlx::query(
            "UPDATE devices SET limits = ?, config_revision = config_revision + 1 WHERE id = ?",
        )
        .bind(names::to_json(limits)?)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Its token is worthless from now on.
    pub async fn remove(&self, id: i64) -> Result<(), DeviceError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        // What the device itself restores goes with it.
        let restoring: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM commands JOIN runs ON runs.id = snapshot_id
             JOIN jobs ON jobs.id = runs.job_id
             WHERE jobs.device_id = ?1 AND commands.device_id <> ?1 AND result IS NULL)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if restoring {
            return Err(DeviceError::Restoring);
        }
        let removed = sqlx::query("DELETE FROM devices WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        (removed == 1).then_some(()).ok_or(DeviceError::Unknown)
    }
}

impl Row {
    fn device(self, now_ms: i64) -> Result<Device, DeviceError> {
        Ok(Device {
            id: self.id,
            name: self.name,
            platform: names::parse(&self.platform)?,
            os_version: self.os_version,
            agent_version: self.agent_version,
            enrolled_at: self.enrolled_ms / 1000,
            last_seen_at: self.last_seen_ms.map(|ms| ms / 1000),
            online: self.last_seen_ms.is_some_and(|ms| now_ms - ms < ONLINE_MS),
            can_keep_both: has_feature(&self.features, FEATURE_KEEP_BOTH),
            can_image: has_feature(&self.features, FEATURE_IMAGE),
            can_hooks: has_feature(&self.features, FEATURE_HOOKS),
            can_limit: has_feature(&self.features, FEATURE_LIMITS),
            can_try: has_feature(&self.features, FEATURE_TRIAL),
            can_folders: has_feature(&self.features, FEATURE_FOLDERS),
            can_drives: has_feature(&self.features, FEATURE_DRIVES),
            limits: limits_of(&self.limits)?,
        })
    }
}

/// What a poll may name; the rest is not kept.
const KNOWN_FEATURES: [&str; 8] = [
    FEATURE_KEEP_BOTH,
    FEATURE_IMAGE,
    FEATURE_HOOKS,
    FEATURE_LIMITS,
    FEATURE_TRIAL,
    FEATURE_MOVED,
    FEATURE_FOLDERS,
    FEATURE_DRIVES,
];

/// As the database has them; a device that never got any has none.
pub fn limits_of(text: &str) -> Result<DeviceLimits, sqlx::Error> {
    match text {
        "{}" => Ok(DeviceLimits::default()),
        text => names::from_json(text),
    }
}

/// Whether `features`, as stored, names `feature`.
pub fn has_feature(features: &str, feature: &str) -> bool {
    features.split(',').any(|named| named == feature)
}

fn checked_name(name: &str) -> Result<&str, DeviceError> {
    let name = name.trim();
    let ok = (1..=100).contains(&name.chars().count()) && !name.chars().any(char::is_control);
    ok.then_some(name).ok_or(DeviceError::Name)
}

fn check_version(version: &str) -> Result<(), DeviceError> {
    let ok = (1..=MAX_VERSION_CHARS).contains(&version.chars().count())
        && !version.chars().any(char::is_control);
    ok.then_some(()).ok_or(DeviceError::Version)
}
