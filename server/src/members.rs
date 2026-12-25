//! The members: people beside the admin, each with a password of their own and the devices given to
//! them. Every change is in force with its transaction: whoever is locked or removed, or is to set
//! a new password, has no session left when it ends.

use std::collections::{BTreeSet, HashMap};

use hangar_backup_protocol::is_invisible;
use hangar_backup_protocol::people::{
    Deed, Member, MemberInvite, MemberSettings, MemberState, ADMIN_NAME, MAX_MEMBERS,
    MAX_MEMBER_NAME_CHARS, MEMBER_INVITE_HOURS,
};
use sqlx::{SqliteConnection, SqlitePool};

use crate::activity::note;
use crate::confirmed::Asked;
use crate::names::to_json;
use crate::passkeys;
use crate::person::Person;
use crate::second_factor;
use crate::secret::{self, NoRandomness};

const INVITE_LIFE_MS: i64 = MEMBER_INVITE_HOURS * 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum MemberError {
    #[error("the name must have 1 to {MAX_MEMBER_NAME_CHARS} visible characters and not be `{ADMIN_NAME}`")]
    Name,
    #[error("there is no such device to give")]
    Device,
    #[error("somebody has this name already")]
    NameTaken,
    #[error("there are at most {MAX_MEMBERS} members")]
    TooMany,
    #[error("there is no such member")]
    Unknown,
    /// A session alone lets nobody in.
    #[error("a new member, a new invite and more devices need the password")]
    Unconfirmed,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct Members {
    pool: SqlitePool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    name: String,
    locked: bool,
    has_password: bool,
    second_factor: bool,
    last_seen_ms: Option<i64>,
    invite_expires_ms: Option<i64>,
}

impl Members {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub async fn any(&self) -> Result<bool, MemberError> {
        Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM members)")
            .fetch_one(&self.pool)
            .await?)
    }

    /// `None` when they are gone.
    pub async fn name(&self, id: i64) -> Result<Option<String>, MemberError> {
        Ok(sqlx::query_scalar("SELECT name FROM members WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?)
    }

    pub async fn list(&self, now_ms: i64) -> Result<Vec<Member>, MemberError> {
        let mut tx = self.pool.begin().await?;
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, name, locked, password IS NOT NULL AS has_password,
                    EXISTS (SELECT 1 FROM second_factors WHERE member_id = members.id)
                      AS second_factor,
                    last_seen_ms, invite_expires_ms
             FROM members ORDER BY name_key, id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let given: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT member_id, device_id FROM member_devices ORDER BY member_id, device_id",
        )
        .fetch_all(&mut *tx)
        .await?;
        drop(tx);
        let mut devices: HashMap<i64, Vec<i64>> = HashMap::new();
        for (member, device) in given {
            devices.entry(member).or_default().push(device);
        }
        let member = |row: Row| Member {
            id: row.id,
            name: row.name,
            state: match (row.locked, row.has_password) {
                (true, _) => MemberState::Locked,
                (false, false) => MemberState::Invited,
                (false, true) => MemberState::Active,
            },
            devices: devices.remove(&row.id).unwrap_or_default(),
            second_factor: row.second_factor,
            last_seen_at: row.last_seen_ms.map(|ms| ms / 1000),
            invited_until: row
                .invite_expires_ms
                .filter(|expires_ms| *expires_ms > now_ms)
                .map(|ms| ms / 1000),
        };
        Ok(rows.into_iter().map(member).collect())
    }

    /// Adds a member, who signs in once they have set a password with the code of the answer.
    pub async fn add(
        &self,
        settings: &MemberSettings,
        asked: Asked<'_>,
        now_ms: i64,
    ) -> Result<MemberInvite, MemberError> {
        let name = checked_name(&settings.name)?;
        let code = secret::token()?;
        let expires_ms = now_ms + INVITE_LIFE_MS;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let members: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM members")
            .fetch_one(&mut *tx)
            .await?;
        if members >= MAX_MEMBERS as i64 {
            return Err(MemberError::TooMany);
        }
        let id = sqlx::query(
            "INSERT INTO members (name, name_key, created_ms, invite_hash, invite_expires_ms)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(name)
        .bind(name_key(name))
        .bind(now_ms)
        .bind(secret::hash(&code).as_slice())
        .bind(expires_ms)
        .execute(&mut *tx)
        .await
        .map_err(taken)?
        .last_insert_rowid();
        give(&mut tx, id, &settings.devices).await?;
        require(asked, &mut tx).await?;
        note(
            &mut tx,
            Person::Admin,
            Deed::MemberAdded,
            Some(name),
            None,
            now_ms,
        )
        .await?;
        tx.commit().await?;
        Ok(MemberInvite {
            member_id: id,
            code: code.to_string(),
            expires_at: expires_ms / 1000,
        })
    }

    pub async fn change(
        &self,
        id: i64,
        settings: &MemberSettings,
        asked: Asked<'_>,
        now_ms: i64,
    ) -> Result<(), MemberError> {
        let name = checked_name(&settings.name)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed = sqlx::query("UPDATE members SET name = ?, name_key = ? WHERE id = ?")
            .bind(name)
            .bind(name_key(name))
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(taken)?
            .rows_affected();
        if changed == 0 {
            return Err(MemberError::Unknown);
        }
        let before: Vec<i64> = sqlx::query_scalar(
            "DELETE FROM member_devices WHERE member_id = ? RETURNING device_id",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        give(&mut tx, id, &settings.devices).await?;
        if settings
            .devices
            .iter()
            .any(|device| !before.contains(device))
        {
            require(asked, &mut tx).await?;
        }
        note(
            &mut tx,
            Person::Admin,
            Deed::MemberChanged,
            Some(name),
            None,
            now_ms,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Their sessions, second factor, open invite and devices go with them.
    pub async fn remove(&self, id: i64, now_ms: i64) -> Result<(), MemberError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let name: Option<String> =
            sqlx::query_scalar("DELETE FROM members WHERE id = ? RETURNING name")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let name = name.ok_or(MemberError::Unknown)?;
        note(
            &mut tx,
            Person::Admin,
            Deed::MemberRemoved,
            Some(&name),
            None,
            now_ms,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Takes the password, the second factor, the passkeys and every session away and lets the member set a new
    /// password. An earlier invite ends. One that is locked stays so.
    pub async fn invite(
        &self,
        id: i64,
        asked: Asked<'_>,
        now_ms: i64,
    ) -> Result<MemberInvite, MemberError> {
        let code = secret::token()?;
        let expires_ms = now_ms + INVITE_LIFE_MS;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let name: Option<String> = sqlx::query_scalar(
            "UPDATE members SET password = NULL, invite_hash = ?, invite_expires_ms = ?
             WHERE id = ? RETURNING name",
        )
        .bind(secret::hash(&code).as_slice())
        .bind(expires_ms)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let name = name.ok_or(MemberError::Unknown)?;
        require(asked, &mut tx).await?;
        end_sessions(&mut tx, id).await?;
        second_factor::remove(&mut tx, Person::Member(id)).await?;
        passkeys::forget(&mut tx, Person::Member(id)).await?;
        note(
            &mut tx,
            Person::Admin,
            Deed::MemberInvited,
            Some(&name),
            None,
            now_ms,
        )
        .await?;
        tx.commit().await?;
        Ok(MemberInvite {
            member_id: id,
            code: code.to_string(),
            expires_at: expires_ms / 1000,
        })
    }

    /// Letting somebody in again needs more than a session.
    pub async fn set_locked(
        &self,
        id: i64,
        locked: bool,
        asked: Asked<'_>,
        now_ms: i64,
    ) -> Result<(), MemberError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row: Option<(String, bool)> =
            sqlx::query_as("SELECT name, locked FROM members WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let (name, before) = row.ok_or(MemberError::Unknown)?;
        if before == locked {
            return Ok(());
        }
        if !locked {
            require(asked, &mut tx).await?;
        }
        sqlx::query("UPDATE members SET locked = ? WHERE id = ?")
            .bind(locked)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if locked {
            end_sessions(&mut tx, id).await?;
        }
        let deed = match locked {
            true => Deed::MemberLocked,
            false => Deed::MemberUnlocked,
        };
        note(&mut tx, Person::Admin, deed, Some(&name), None, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    /// For a member who lost both the phone and the recovery codes. The password stays.
    pub async fn remove_second_factor(
        &self,
        id: i64,
        asked: Asked<'_>,
        now_ms: i64,
    ) -> Result<(), MemberError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM members WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        let name = name.ok_or(MemberError::Unknown)?;
        require(asked, &mut tx).await?;
        if second_factor::remove(&mut tx, Person::Member(id)).await? {
            let deed = Deed::SecondFactorOff;
            note(&mut tx, Person::Admin, deed, Some(&name), None, now_ms).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Last, so that nobody types a password for what does not work anyway.
async fn require(asked: Asked<'_>, tx: &mut SqliteConnection) -> Result<(), MemberError> {
    let enough = asked.is_enough(tx).await?;
    enough.then_some(()).ok_or(MemberError::Unconfirmed)
}

async fn end_sessions(tx: &mut SqliteConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE member_id = ?")
        .bind(id)
        .execute(tx)
        .await?;
    Ok(())
}

async fn give(tx: &mut SqliteConnection, id: i64, devices: &[i64]) -> Result<(), MemberError> {
    let devices: BTreeSet<i64> = devices.iter().copied().collect();
    let given = sqlx::query(
        "INSERT INTO member_devices (member_id, device_id)
         SELECT ?1, id FROM devices WHERE id IN (SELECT value FROM json_each(?2))",
    )
    .bind(id)
    .bind(to_json(&devices)?)
    .execute(tx)
    .await?
    .rows_affected();
    (given == devices.len() as u64)
        .then_some(())
        .ok_or(MemberError::Device)
}

fn taken(error: sqlx::Error) -> MemberError {
    match &error {
        sqlx::Error::Database(cause) if cause.is_unique_violation() => MemberError::NameTaken,
        _ => MemberError::Database(error),
    }
}

/// How names are compared: in any case of letters, also where a lower case letter has more than
/// one upper case form.
pub fn name_key(name: &str) -> String {
    name.trim().to_uppercase().to_lowercase()
}

fn checked_name(name: &str) -> Result<&str, MemberError> {
    let name = name.trim();
    let sound = (1..=MAX_MEMBER_NAME_CHARS).contains(&name.chars().count())
        && !name.chars().any(misleads)
        && name_key(name) != ADMIN_NAME;
    sound.then_some(name).ok_or(MemberError::Name)
}

/// Shows nothing, or changes how the rest is shown, so that one name could pass for another.
fn misleads(c: char) -> bool {
    is_invisible(c) || (c.is_whitespace() && c != ' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_visible_and_not_the_admins() {
        for (name, sound) in [
            (" Anna ", Some("Anna")),
            ("Zoë O'Neil", Some("Zoë O'Neil")),
            ("", None),
            ("  ", None),
            ("admin", None),
            (" ADMIN ", None),
            ("ad\u{200B}min", None),
            ("Anna\u{202E}", None),
            ("An\nna", None),
            ("An\u{A0}na", None),
        ] {
            assert_eq!(checked_name(name).ok(), sound, "{name:?}");
        }
        let longest = "ä".repeat(MAX_MEMBER_NAME_CHARS);
        assert!(checked_name(&longest).is_ok());
        assert!(checked_name(&format!("{longest}ä")).is_err());
    }

    #[test]
    fn names_are_compared_in_any_case() {
        assert_eq!(name_key(" ANNA"), name_key("anna"));
        assert_eq!(name_key("STRASSE"), name_key("straße"));
        assert_eq!(name_key("ΟΔΟΣ"), name_key("οδοσ"));
        assert_ne!(name_key("anna"), name_key("anne"));
    }
}
