//! Who did what, for the admin: kept for [`ACTIVITY_DAYS`], and never with the name of a file.
//! Whoever changes something writes its entry with [`note`] in the same transaction.

use hangar_backup_protocol::people::{Activity, Deed, Role, ACTIVITY_DAYS};
use sqlx::{SqliteConnection, SqlitePool};

use crate::names::{name, parse};
use crate::person::Person;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// What can be repeated without end is noted once in this time.
const REPEAT_MS: i64 = 60 * 60 * 1000;
/// Of one person; the oldest go first, so nobody pushes the entries of others out or fills the
/// disk.
const MAX_PER_PERSON: i64 = 5000;
const DEFAULT_LISTED: u32 = 50;
const MAX_LISTED: u32 = 200;

/// Writes an entry. `about` is the name of the device, job or member it was done to, never of a
/// file; `count` how many, for deleted backups.
pub async fn note(
    connection: &mut SqliteConnection,
    who: Person,
    deed: Deed,
    about: Option<&str>,
    count: Option<u64>,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    let role = name(who.role())?;
    sqlx::query(
        "INSERT INTO activity (at_ms, role, member_id, member, deed, about, count)
         VALUES (?1, ?2, ?3, (SELECT name FROM members WHERE id = ?3), ?4, ?5, ?6)",
    )
    .bind(now_ms)
    .bind(&role)
    .bind(who.member_id())
    .bind(name(deed)?)
    .bind(about)
    .bind(count.map(|count| i64::try_from(count).unwrap_or(i64::MAX)))
    .execute(&mut *connection)
    .await?;
    sqlx::query(
        "DELETE FROM activity WHERE role = ?1 AND member_id IS ?2 AND id <=
           (SELECT id FROM activity WHERE role = ?1 AND member_id IS ?2
            ORDER BY id DESC LIMIT 1 OFFSET ?3)",
    )
    .bind(&role)
    .bind(who.member_id())
    .bind(MAX_PER_PERSON)
    .execute(connection)
    .await?;
    Ok(())
}

/// The name of a device for an entry about it; `None` when it is gone.
pub async fn device_name(
    connection: &mut SqliteConnection,
    device: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM devices WHERE id = ?")
        .bind(device)
        .fetch_optional(connection)
        .await
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    at_ms: i64,
    role: String,
    member: Option<String>,
    deed: String,
    about: Option<String>,
    count: Option<i64>,
}

pub struct ActivityLog {
    pool: SqlitePool,
}

impl ActivityLog {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Newest first; `before` is the last id of the page before.
    pub async fn list(
        &self,
        before: Option<i64>,
        limit: Option<u32>,
    ) -> Result<Vec<Activity>, sqlx::Error> {
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT id, at_ms, role, member, deed, about, count FROM activity
             WHERE id < ? ORDER BY id DESC LIMIT ?",
        )
        .bind(before.unwrap_or(i64::MAX))
        .bind(limit.unwrap_or(DEFAULT_LISTED).clamp(1, MAX_LISTED))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                Ok(Activity {
                    id: row.id,
                    at: row.at_ms.div_euclid(1000),
                    role: parse(&row.role)?,
                    member: row.member,
                    deed: parse(&row.deed)?,
                    about: row.about,
                    count: row.count.map(i64::unsigned_abs),
                })
            })
            .collect()
    }

    /// Something of a backup was sent to a browser. An entry that cannot be written is no reason to
    /// refuse the download.
    pub async fn downloaded(&self, who: Person, snapshot: i64, now_ms: i64) {
        let about = "SELECT devices.name FROM runs JOIN devices ON devices.id = device_id
                     WHERE runs.id = ?";
        let noted = async {
            if self
                .is_noted(
                    who.role(),
                    who.member_id(),
                    Deed::Downloaded,
                    now_ms,
                    Some(snapshot),
                )
                .await?
            {
                return Ok(());
            }
            let about: Option<String> = sqlx::query_scalar(about)
                .bind(snapshot)
                .fetch_optional(&self.pool)
                .await?;
            self.once(
                who.role(),
                who.member_id(),
                Deed::Downloaded,
                about,
                Some(snapshot),
                now_ms,
            )
            .await
        };
        if let Err(error) = noted.await {
            eprintln!("error: noting a download: {error}");
        }
    }

    /// A sign-in failed. `None`: with a name nobody has, which is not kept; it may be a password
    /// typed into the wrong field.
    pub async fn sign_in_failed(&self, who: Option<Person>, now_ms: i64) {
        let (role, member) = match who {
            Some(who) => (who.role(), who.member_id()),
            None => (Role::Member, None),
        };
        let deed = Deed::SignInFailed;
        let noted = async {
            if self.is_noted(role, member, deed, now_ms, None).await? {
                return Ok(());
            }
            self.once(role, member, deed, None, None, now_ms).await
        };
        if let Err(error) = noted.await {
            eprintln!("error: noting a failed sign-in: {error}");
        }
    }

    /// Whether this was noted in the last hour, asked first: writing holds up everything else.
    async fn is_noted(
        &self,
        role: Role,
        member: Option<i64>,
        deed: Deed,
        now_ms: i64,
        subject: Option<i64>,
    ) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM activity
               WHERE role = ? AND member_id IS ? AND deed = ? AND at_ms > ? AND at_ms <= ?
                 AND subject IS ?)",
        )
        .bind(name(role)?)
        .bind(member)
        .bind(name(deed)?)
        .bind(now_ms - REPEAT_MS)
        .bind(now_ms)
        .bind(subject)
        .fetch_one(&self.pool)
        .await
    }

    /// One statement, so two at the same moment make one entry.
    async fn once(
        &self,
        role: Role,
        member: Option<i64>,
        deed: Deed,
        about: Option<String>,
        subject: Option<i64>,
        now_ms: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO activity (at_ms, role, member_id, member, deed, about, subject)
             SELECT ?1, ?2, ?3, (SELECT name FROM members WHERE id = ?3), ?4, ?5, ?6
             WHERE NOT EXISTS (SELECT 1 FROM activity
               WHERE role = ?2 AND member_id IS ?3 AND deed = ?4 AND at_ms > ?7 AND at_ms <= ?1
                 AND subject IS ?6)",
        )
        .bind(now_ms)
        .bind(name(role)?)
        .bind(member)
        .bind(name(deed)?)
        .bind(about)
        .bind(subject)
        .bind(now_ms - REPEAT_MS)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Forgets what is too old.
    pub async fn tidy(&self, now_ms: i64) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM activity WHERE at_ms <= ?")
            .bind(now_ms - ACTIVITY_DAYS * DAY_MS)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
