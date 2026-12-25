//! Devices and the invites that connect them.

use std::sync::Arc;

use hangar_backup_protocol::admin::Device;
use hangar_backup_protocol::agent::{
    DeviceLimits, DevicePause, DeviceToken, EnrollRequest, EnrollResponse, FEATURE_DISKS,
    FEATURE_DRIVES, FEATURE_FOLDERS, FEATURE_HOOKS, FEATURE_IMAGE, FEATURE_KEEP_BOTH,
    FEATURE_LIMITS, FEATURE_MEASURE, FEATURE_MOVED, FEATURE_NO_LINKS, FEATURE_PAUSE, FEATURE_TRIAL,
    FEATURE_UPDATE, FEATURE_WAKE,
};
use hangar_backup_protocol::ease::{
    Pause, PauseRequest, PausedBy, Quota, MAX_PAUSE_MINUTES, MIN_QUOTA,
};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::upkeep::{DeviceLook, MAX_GROUP_CHARS};
use hangar_backup_protocol::{is_invisible, Target};
use sqlx::{SqliteConnection, SqlitePool};
use zeroize::Zeroizing;

use crate::activity::note;
use crate::clock::now_ms;
use crate::names;
use crate::person::{in_scope, Person};
use crate::secret::{self, NoRandomness};
use crate::store::{Going, LockClock};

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
    #[error("a pause lasts 1 to {MAX_PAUSE_MINUTES} minutes, or until somebody goes on")]
    Pause,
    #[error("the limit of a device is at least {MIN_QUOTA} bytes")]
    Quota,
    #[error("a group has 1 to {MAX_GROUP_CHARS} visible characters")]
    Look,
    #[error("the agent of that device cannot do this yet")]
    Unsupported,
    #[error("another device is restoring a backup of this one")]
    Restoring,
    #[error("a backup of this device is locked; nobody can delete it yet")]
    Locked {
        /// Seconds since 1970.
        until: i64,
    },
    #[error("the device token is not valid")]
    Token,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct Devices {
    pool: SqlitePool,
    lock_clock: Arc<LockClock>,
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
    #[sqlx(flatten)]
    pause: PauseRow,
    wake: bool,
    quota_bytes: Option<i64>,
    used_bytes: i64,
    used_ms: Option<i64>,
    detached: bool,
    look_group: Option<String>,
    look_icon: String,
    look_color: String,
    look_position: i32,
}

/// The pause of a device as the database has it.
#[derive(sqlx::FromRow)]
pub struct PauseRow {
    pause_since_ms: Option<i64>,
    pause_until_ms: Option<i64>,
    paused_by: Option<String>,
}

impl PauseRow {
    /// `None` without one, and once it is over: the server takes it away a little later.
    pub fn pause(&self, now_ms: i64) -> Result<Option<Pause>, sqlx::Error> {
        let (Some(since_ms), Some(by)) = (self.pause_since_ms, &self.paused_by) else {
            return Ok(None);
        };
        if self.pause_until_ms.is_some_and(|until| until <= now_ms) {
            return Ok(None);
        }
        Ok(Some(Pause {
            since_ms,
            until_ms: self.pause_until_ms,
            by: names::parse(by)?,
        }))
    }
}

/// Whether the backups of a device are paused.
pub async fn is_paused(
    connection: &mut SqliteConnection,
    device: i64,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let row: Option<PauseRow> = sqlx::query_as(
        "SELECT pause_since_ms, pause_until_ms, paused_by FROM devices WHERE id = ?",
    )
    .bind(device)
    .fetch_optional(connection)
    .await?;
    let pause = row.map(|row| row.pause(now_ms)).transpose()?;
    Ok(pause.flatten().is_some())
}

impl Devices {
    pub fn new(pool: SqlitePool, lock_clock: Arc<LockClock>) -> Self {
        Self { pool, lock_clock }
    }

    /// A code that connects one device, and when it expires (milliseconds).
    pub async fn invite(&self, now_ms: i64) -> Result<(Zeroizing<String>, i64), DeviceError> {
        let code = secret::token()?;
        let expires_ms = now_ms + INVITE_LIFE_MS;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM invites WHERE expires_ms <= ?")
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO invites (code_hash, expires_ms) VALUES (?, ?)")
            .bind(secret::hash(&code).as_slice())
            .bind(expires_ms)
            .execute(&mut *tx)
            .await?;
        let deed = Deed::DeviceInvited;
        note(&mut tx, Person::Admin, deed, None, None, now_ms).await?;
        tx.commit().await?;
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
        // The admin let it in with the invite, whoever used it.
        let deed = Deed::DeviceAdded;
        note(&mut tx, Person::Admin, deed, Some(name), None, now_ms).await?;
        tx.commit().await?;
        Ok(EnrollResponse {
            device_id,
            token: DeviceToken(token.to_string()),
        })
    }

    /// The device a token belongs to.
    pub async fn authenticate(&self, token: &str) -> Result<i64, DeviceError> {
        sqlx::query_scalar("SELECT id FROM devices WHERE token_hash = ? AND detached_ms IS NULL")
            .bind(secret::hash(token).as_slice())
            .fetch_optional(&self.pool)
            .await?
            .ok_or(DeviceError::Token)
    }

    /// Notes a sign of life. `features` is what the agent says it can do; only the ones this
    /// server knows are kept. `target` is the system it was built for, and kept only when there is
    /// such a one.
    pub async fn seen(
        &self,
        id: i64,
        agent_version: &str,
        features: &str,
        target: &str,
        now_ms: i64,
    ) -> Result<(), DeviceError> {
        check_version(agent_version)?;
        let known: Vec<&str> = features
            .split(',')
            .filter(|feature| KNOWN_FEATURES.contains(feature))
            .collect();
        let target = target.parse::<Target>().ok().map(|_| target);
        // An agent that gains a feature must be told of the jobs it was not given before, and of the
        // limits, the pause and the waking up an older version did not understand.
        sqlx::query(
            "UPDATE devices SET last_seen_ms = ?1, agent_version = ?2, features = ?3,
               target = ?5,
               config_revision = config_revision + (features <> ?3 AND (limits <> '{}' OR wake
                 OR pause_since_ms IS NOT NULL OR EXISTS
                 (SELECT 1 FROM jobs WHERE device_id = devices.id
                  AND COALESCE(json_type(settings, '$.image'),
                               json_type(settings, '$.hooks'),
                               json_type(settings, '$.on_connect')) IS NOT NULL)))
             WHERE id = ?4 AND detached_ms IS NULL",
        )
        .bind(now_ms)
        .bind(agent_version)
        .bind(known.join(","))
        .bind(id)
        .bind(target)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Every device.
    pub async fn list(&self, now_ms: i64) -> Result<Vec<Device>, DeviceError> {
        self.list_of(Person::Admin, now_ms).await
    }

    /// The devices a person may see.
    pub async fn list_of(&self, who: Person, now_ms: i64) -> Result<Vec<Device>, DeviceError> {
        let rows: Vec<Row> = sqlx::query_as(concat!(
            "SELECT id, name, platform, os_version, agent_version, enrolled_ms, last_seen_ms,
                    features, limits, pause_since_ms, pause_until_ms, paused_by, wake,
                    quota_bytes, used_bytes, used_ms, detached_ms IS NOT NULL AS detached,
                    look_group, look_icon, look_color, look_position
             FROM devices WHERE ",
            in_scope!("id", "?1"),
            " ORDER BY name COLLATE NOCASE, id",
        ))
        .bind(who.member_id())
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

    /// What the agents that can replace themselves were built for.
    pub async fn targets(&self) -> Result<Vec<(i64, Target)>, DeviceError> {
        let rows: Vec<(i64, String, String)> =
            sqlx::query_as("SELECT id, features, target FROM devices WHERE target IS NOT NULL")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, features, _)| has_feature(features, FEATURE_UPDATE))
            .filter_map(|(id, _, target)| Some((id, target.parse().ok()?)))
            .collect())
    }

    /// Pauses the backups of a device, or goes on with `None`.
    pub async fn set_pause(
        &self,
        id: i64,
        request: Option<PauseRequest>,
        now_ms: i64,
    ) -> Result<(), DeviceError> {
        check_pause(request)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row: Option<(String, bool, String)> = sqlx::query_as(
            "SELECT features, pause_since_ms IS NOT NULL, name FROM devices WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let (features, paused, name) = row.ok_or(DeviceError::Unknown)?;
        // A pause from before the agent went back to an older version can always be ended.
        let ends = request.is_none() && paused;
        if !ends && !has_feature(&features, FEATURE_PAUSE) {
            return Err(DeviceError::Unsupported);
        }
        store_pause(&mut tx, id, request, PausedBy::Admin, now_ms, now_ms).await?;
        if request.is_some() {
            let deed = Deed::DevicePaused;
            note(&mut tx, Person::Admin, deed, Some(&name), None, now_ms).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// What somebody at the device changed, maybe long ago. The later change counts, also against
    /// one of the admin.
    pub async fn pause_from_device(
        &self,
        id: i64,
        change: DevicePause,
        now_ms: i64,
    ) -> Result<(), DeviceError> {
        check_pause(change.pause)?;
        let ago_ms = i64::try_from(change.seconds_ago).unwrap_or(i64::MAX);
        let changed_ms = now_ms.saturating_sub(ago_ms.saturating_mul(1000)).max(0);
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let last_ms: Option<i64> = sqlx::query_scalar(
            "SELECT pause_changed_ms FROM devices WHERE id = ? AND detached_ms IS NULL",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        // One from the future is of a clock that was wrong.
        let last_ms = last_ms.ok_or(DeviceError::Unknown)?.min(now_ms);
        if changed_ms < last_ms {
            // The agent goes by its own change until it hears what counts instead.
            sqlx::query("UPDATE devices SET config_revision = config_revision + 1 WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        } else {
            let by = PausedBy::Device;
            store_pause(&mut tx, id, change.pause, by, changed_ms, now_ms).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Takes away the pauses that are over. `true` when a device has to hear of it.
    pub async fn end_pauses(&self, now_ms: i64) -> Result<bool, DeviceError> {
        let ended = sqlx::query(
            "UPDATE devices SET pause_since_ms = NULL, pause_until_ms = NULL, paused_by = NULL,
               config_revision = config_revision + 1
             WHERE pause_until_ms <= ?",
        )
        .bind(now_ms)
        .execute(&self.pool)
        .await?;
        Ok(ended.rows_affected() > 0)
    }

    /// Whether the computer wakes for its schedule.
    pub async fn set_wake(&self, id: i64, wake: bool) -> Result<(), DeviceError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        require_feature(&mut tx, id, FEATURE_WAKE).await?;
        sqlx::query(
            "UPDATE devices SET wake = ?, config_revision = config_revision + 1 WHERE id = ?",
        )
        .bind(wake)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// How much its backups may take; `None` for no limit. Only the server looks at it.
    pub async fn set_quota(&self, id: i64, bytes: Option<u64>) -> Result<(), DeviceError> {
        if bytes.is_some_and(|bytes| bytes < MIN_QUOTA) {
            return Err(DeviceError::Quota);
        }
        let bytes = bytes.map(i64::try_from).transpose();
        let bytes = bytes.map_err(|_| DeviceError::Quota)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row: Option<(String, Option<i64>)> =
            sqlx::query_as("SELECT name, quota_bytes FROM devices WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let (name, before) = row.ok_or(DeviceError::Unknown)?;
        if before == bytes {
            return Ok(());
        }
        sqlx::query("UPDATE devices SET quota_bytes = ? WHERE id = ?")
            .bind(bytes)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let deed = Deed::QuotaSet;
        note(&mut tx, Person::Admin, deed, Some(&name), None, now_ms()).await?;
        tx.commit().await?;
        Ok(())
    }

    /// How the interface shows it, the same for everybody.
    pub async fn set_look(&self, id: i64, look: &DeviceLook) -> Result<(), DeviceError> {
        let group = look.group.as_deref().map(checked_group).transpose()?;
        let changed = sqlx::query(
            "UPDATE devices SET look_group = ?, look_icon = ?, look_color = ?, look_position = ?
             WHERE id = ?",
        )
        .bind(group)
        .bind(names::name(look.icon)?)
        .bind(names::name(look.color)?)
        .bind(look.position)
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
        require_feature(&mut tx, id, FEATURE_LIMITS).await?;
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

    /// Its token is worthless from now on, and its backups are gone. None of them may be locked.
    pub async fn remove(&self, id: i64) -> Result<(), DeviceError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(until) = self.lock_clock.hold(&mut tx, Going::Device(id)).await? {
            return Err(DeviceError::Locked { until });
        }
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
        let name: Option<String> =
            sqlx::query_scalar("DELETE FROM devices WHERE id = ? RETURNING name")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let name = name.ok_or(DeviceError::Unknown)?;
        let deed = Deed::DeviceDeleted;
        note(&mut tx, Person::Admin, deed, Some(&name), None, now_ms()).await?;
        tx.commit().await?;
        Ok(())
    }
}

impl Row {
    fn device(self, now_ms: i64) -> Result<Device, DeviceError> {
        Ok(Device {
            can_no_links: has_feature(&self.features, FEATURE_NO_LINKS),
            detached: self.detached,
            id: self.id,
            name: self.name,
            platform: names::parse(&self.platform)?,
            os_version: self.os_version,
            agent_version: self.agent_version,
            enrolled_at: self.enrolled_ms / 1000,
            last_seen_at: self.last_seen_ms.map(|ms| ms / 1000),
            online: !self.detached && self.last_seen_ms.is_some_and(|ms| now_ms - ms < ONLINE_MS),
            can_keep_both: has_feature(&self.features, FEATURE_KEEP_BOTH),
            can_image: has_feature(&self.features, FEATURE_IMAGE),
            can_disks: has_feature(&self.features, FEATURE_DISKS),
            can_hooks: has_feature(&self.features, FEATURE_HOOKS),
            can_limit: has_feature(&self.features, FEATURE_LIMITS),
            can_try: has_feature(&self.features, FEATURE_TRIAL),
            can_folders: has_feature(&self.features, FEATURE_FOLDERS),
            can_drives: has_feature(&self.features, FEATURE_DRIVES),
            limits: limits_of(&self.limits)?,
            can_pause: has_feature(&self.features, FEATURE_PAUSE),
            pause: self.pause.pause(now_ms)?,
            can_wake: has_feature(&self.features, FEATURE_WAKE),
            wake: self.wake,
            quota: Some(Quota {
                bytes: self.quota_bytes.map(i64::unsigned_abs),
                used_bytes: self.used_bytes.unsigned_abs(),
                measured_ms: self.used_ms,
            }),
            // [`crate::app::App::devices`] knows the programs.
            update: None,
            can_measure: has_feature(&self.features, FEATURE_MEASURE),
            look: DeviceLook {
                group: self.look_group,
                icon: names::parse(&self.look_icon)?,
                color: names::parse(&self.look_color)?,
                position: self.look_position,
            },
        })
    }
}

/// What a poll may name; the rest is not kept.
const KNOWN_FEATURES: [&str; 14] = [
    FEATURE_KEEP_BOTH,
    FEATURE_IMAGE,
    FEATURE_DISKS,
    FEATURE_HOOKS,
    FEATURE_LIMITS,
    FEATURE_TRIAL,
    FEATURE_MOVED,
    FEATURE_FOLDERS,
    FEATURE_DRIVES,
    FEATURE_PAUSE,
    FEATURE_WAKE,
    FEATURE_UPDATE,
    FEATURE_NO_LINKS,
    FEATURE_MEASURE,
];

fn check_pause(request: Option<PauseRequest>) -> Result<(), DeviceError> {
    let minutes = request.and_then(|request| request.minutes);
    match minutes.is_none_or(|minutes| (1..=MAX_PAUSE_MINUTES).contains(&minutes)) {
        true => Ok(()),
        false => Err(DeviceError::Pause),
    }
}

/// The time of a pause runs from the change; one that is over by now was none any more.
async fn store_pause(
    tx: &mut SqliteConnection,
    device: i64,
    request: Option<PauseRequest>,
    by: PausedBy,
    changed_ms: i64,
    now_ms: i64,
) -> Result<(), DeviceError> {
    let until_ms = |request: PauseRequest| {
        let minutes = request.minutes?;
        Some(changed_ms + i64::from(minutes) * 60 * 1000)
    };
    let pause = request
        .map(|request| (changed_ms, until_ms(request)))
        .filter(|(_, until)| until.is_none_or(|until| until > now_ms));
    sqlx::query(
        "UPDATE devices SET pause_since_ms = ?, pause_until_ms = ?, paused_by = ?,
           pause_changed_ms = ?, config_revision = config_revision + 1
         WHERE id = ?",
    )
    .bind(pause.map(|(since, _)| since))
    .bind(pause.and_then(|(_, until)| until))
    .bind(pause.map(|_| names::name(by)).transpose()?)
    .bind(changed_ms)
    .bind(device)
    .execute(tx)
    .await?;
    Ok(())
}

async fn require_feature(
    tx: &mut SqliteConnection,
    device: i64,
    feature: &str,
) -> Result<(), DeviceError> {
    let features: Option<String> = sqlx::query_scalar("SELECT features FROM devices WHERE id = ?")
        .bind(device)
        .fetch_optional(tx)
        .await?;
    match has_feature(&features.ok_or(DeviceError::Unknown)?, feature) {
        true => Ok(()),
        false => Err(DeviceError::Unsupported),
    }
}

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

fn checked_group(group: &str) -> Result<&str, DeviceError> {
    let group = group.trim();
    let ok =
        (1..=MAX_GROUP_CHARS).contains(&group.chars().count()) && !group.chars().any(is_invisible);
    ok.then_some(group).ok_or(DeviceError::Look)
}

fn check_version(version: &str) -> Result<(), DeviceError> {
    let ok = (1..=MAX_VERSION_CHARS).contains(&version.chars().count())
        && !version.chars().any(char::is_control);
    ok.then_some(()).ok_or(DeviceError::Version)
}
