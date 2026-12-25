//! Who did what, for the admin: kept for [`ACTIVITY_DAYS`], and never with the name of a file.
//! Whoever changes something writes its entry with [`note`] in the same transaction.

use std::net::IpAddr;

use hangar_backup_protocol::people::{Activity, Actor, Deed, Role, ACTIVITY_DAYS};
use sqlx::{SqliteConnection, SqlitePool};

use crate::names::{name, parse};
use crate::person::Person;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// What a member or a stranger can repeat without end is noted once in this time. In
/// [`ACTIVITY_DAYS`] that is at most 4320 entries of one deed about one device, so no other entry has
/// to go for them.
const REPEAT_MS: i64 = 60 * 60 * 1000;
/// Two at the same moment are not always written in the order of their times, so an entry may be this
/// much newer. One that is later still comes from a clock that was set back and does not count.
const DISORDER_MS: i64 = 60 * 1000;
/// Of the admin, the boot sticks or the guests and one deed; the oldest go first.
const MAX_PER_DEED: i64 = 5000;
const DEFAULT_LISTED: u32 = 50;
const MAX_LISTED: u32 = 200;

/// Writes an entry. `about` is the name of the device, job or member it was done to, never of a
/// file; `count` how many, for deleted backups.
///
/// What a member does again within [`REPEAT_MS`] is counted in the entry that is there.
pub async fn note(
    connection: &mut SqliteConnection,
    who: Person,
    deed: Deed,
    about: Option<&str>,
    count: Option<u64>,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    let role = name(who.role())?;
    if let Person::Member(member) = who {
        let again = sqlx::query(
            "UPDATE activity SET count = COALESCE(count, 1) + 1 WHERE id =
               (SELECT id FROM activity
                WHERE role = ? AND member_id = ? AND deed = ? AND at_ms > ? AND at_ms <= ?
                  AND about IS ?
                ORDER BY id DESC LIMIT 1)",
        )
        .bind(&role)
        .bind(member)
        .bind(name(deed)?)
        .bind(now_ms - REPEAT_MS)
        .bind(now_ms + DISORDER_MS)
        .bind(about)
        .execute(&mut *connection)
        .await?;
        if again.rows_affected() > 0 {
            return Ok(());
        }
    }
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
    if who == Person::Admin {
        drop_oldest(connection, Actor::Admin, deed).await?;
    }
    Ok(())
}

/// The same, with an entry of its own for each of the first `most` in [`REPEAT_MS`]: the notices go by
/// new entries, and somebody else may be the one who does it again.
pub async fn note_each(
    connection: &mut SqliteConnection,
    who: Person,
    deed: Deed,
    most: i64,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    let (role, deed_name) = (name(who.role())?, name(deed)?);
    let noted = sqlx::query(
        "INSERT INTO activity (at_ms, role, member_id, member, deed)
         SELECT ?1, ?2, ?3, (SELECT name FROM members WHERE id = ?3), ?4
         WHERE ?5 > (SELECT COUNT(*) FROM activity
           WHERE role = ?2 AND member_id IS ?3 AND deed = ?4 AND at_ms > ?6 AND at_ms <= ?7)",
    )
    .bind(now_ms)
    .bind(role)
    .bind(who.member_id())
    .bind(deed_name)
    .bind(most)
    .bind(now_ms - REPEAT_MS)
    .bind(now_ms + DISORDER_MS)
    .execute(&mut *connection)
    .await?;
    match noted.rows_affected() {
        0 => note(connection, who, deed, None, None, now_ms).await,
        _ if who == Person::Admin => drop_oldest(connection, Actor::Admin, deed).await,
        _ => Ok(()),
    }
}

/// Somebody showed the password of `who` and not the code, `wrong` codes after it. An entry of its
/// own each time, whose id it returns: the notices go by new ones.
pub async fn note_missing_code(
    connection: &mut SqliteConnection,
    who: Person,
    wrong: i64,
    now_ms: i64,
) -> Result<i64, sqlx::Error> {
    let entry = sqlx::query(
        "INSERT INTO activity (at_ms, role, member_id, member, deed, count)
         VALUES (?1, ?2, ?3, (SELECT name FROM members WHERE id = ?3), ?4, NULLIF(?5, 0))",
    )
    .bind(now_ms)
    .bind(name(who.role())?)
    .bind(who.member_id())
    .bind(name(Deed::CodeMissing)?)
    .bind(wrong)
    .execute(&mut *connection)
    .await?
    .last_insert_rowid();
    if who == Person::Admin {
        drop_oldest(connection, Actor::Admin, Deed::CodeMissing).await?;
    }
    Ok(entry)
}

/// One more in an entry of [`note_missing_code`].
pub async fn more_wrong_codes(
    connection: &mut SqliteConnection,
    entry: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE activity SET count = COALESCE(count, 0) + 1 WHERE id = ?")
        .bind(entry)
        .execute(connection)
        .await?;
    Ok(())
}

/// The same for a boot stick. `address`: where it asked from.
pub async fn note_stick(
    connection: &mut SqliteConnection,
    deed: Deed,
    about: Option<&str>,
    address: Option<IpAddr>,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO activity (at_ms, role, deed, about, address) VALUES (?, ?, ?, ?, ?)")
        .bind(now_ms)
        .bind(name(Actor::Stick)?)
        .bind(name(deed)?)
        .bind(about)
        .bind(address.map(|address| address.to_canonical().to_string()))
        .execute(&mut *connection)
        .await?;
    drop_oldest(connection, Actor::Stick, deed).await
}

/// Beyond [`MAX_PER_DEED`].
async fn drop_oldest(
    connection: &mut SqliteConnection,
    actor: Actor,
    deed: Deed,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM activity WHERE role = ?1 AND member_id IS NULL AND deed = ?2 AND id <=
           (SELECT id FROM activity WHERE role = ?1 AND member_id IS NULL AND deed = ?2
            ORDER BY id DESC LIMIT 1 OFFSET ?3)",
    )
    .bind(name(actor)?)
    .bind(name(deed)?)
    .bind(MAX_PER_DEED)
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
    address: Option<String>,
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
            "SELECT id, at_ms, role, member, deed, about, count, address FROM activity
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
                    address: row.address,
                })
            })
            .collect()
    }

    /// The name of the job while the alarm of this run is open.
    pub async fn open_alarm(&self, run: i64) -> Result<Option<String>, sqlx::Error> {
        let name: Option<Option<String>> = sqlx::query_scalar(
            "SELECT json_extract(settings, '$.name') FROM alarms
               JOIN runs ON runs.id = run_id JOIN jobs ON jobs.id = job_id
             WHERE run_id = ? AND dismissed_ms IS NULL",
        )
        .bind(run)
        .fetch_optional(&self.pool)
        .await?;
        Ok(name.flatten())
    }

    /// The name of the device while the admin keeps this backup of it.
    pub async fn kept_backup(&self, run: i64) -> Result<Option<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT devices.name FROM runs JOIN devices ON devices.id = device_id
             WHERE runs.id = ? AND kept IS NOT NULL",
        )
        .bind(run)
        .fetch_optional(&self.pool)
        .await
    }

    /// What the admin did, where the change itself does not write the entry. It is done already, so
    /// an entry that cannot be written is no error of the request.
    pub async fn done(&self, deed: Deed, about: Option<&str>, now_ms: i64) {
        let noted = async {
            let mut connection = self.pool.acquire().await?;
            note(&mut connection, Person::Admin, deed, about, None, now_ms).await
        };
        if let Err(error) = noted.await {
            eprintln!("error: noting what the admin did: {error}");
        }
    }

    /// Something of a backup was sent to a browser. An entry that cannot be written is no reason to
    /// refuse the download.
    pub async fn downloaded(&self, who: Person, snapshot: i64, now_ms: i64) {
        let (role, member) = (Actor::from(who.role()), who.member_id());
        let deed = Deed::Downloaded;
        let noted = async {
            let device: Option<(i64, String)> = sqlx::query_as(
                "SELECT devices.id, devices.name FROM runs JOIN devices ON devices.id = device_id
                 WHERE runs.id = ?",
            )
            .bind(snapshot)
            .fetch_optional(&self.pool)
            .await?;
            let (device, about) = device.unzip();
            if self.is_noted(role, member, deed, now_ms, device).await? {
                return Ok(());
            }
            self.once(role, member, deed, about, device, now_ms).await
        };
        if let Err(error) = noted.await {
            eprintln!("error: noting a download: {error}");
        }
    }

    /// Somebody downloaded the shared file of this backup.
    pub async fn share_used(&self, share: i64, snapshot: i64, now_ms: i64) {
        let (role, deed) = (Actor::Guest, Deed::ShareUsed);
        let noted = async {
            if self.is_noted(role, None, deed, now_ms, Some(share)).await? {
                return Ok(());
            }
            let about: Option<String> = sqlx::query_scalar(
                "SELECT devices.name FROM runs JOIN devices ON devices.id = device_id
                 WHERE runs.id = ?",
            )
            .bind(snapshot)
            .fetch_optional(&self.pool)
            .await?;
            self.once(role, None, deed, about, Some(share), now_ms)
                .await?;
            drop_oldest(&mut *self.pool.acquire().await?, role, deed).await
        };
        if let Err(error) = noted.await {
            eprintln!("error: noting a download through a link: {error}");
        }
    }

    /// A sign-in failed. `None`: with a name nobody has, which is not kept; it may be a password
    /// typed into the wrong field.
    pub async fn sign_in_failed(&self, who: Option<Person>, now_ms: i64) {
        let (role, member) = match who {
            Some(who) => (who.role(), who.member_id()),
            None => (Role::Member, None),
        };
        let role = Actor::from(role);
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
        role: Actor,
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
        .bind(now_ms + DISORDER_MS)
        .bind(subject)
        .fetch_one(&self.pool)
        .await
    }

    /// One statement, so two at the same moment make one entry.
    async fn once(
        &self,
        role: Actor,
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
               WHERE role = ?2 AND member_id IS ?3 AND deed = ?4 AND at_ms > ?7 AND at_ms <= ?8
                 AND subject IS ?6)",
        )
        .bind(now_ms)
        .bind(name(role)?)
        .bind(member)
        .bind(name(deed)?)
        .bind(about)
        .bind(subject)
        .bind(now_ms - REPEAT_MS)
        .bind(now_ms + DISORDER_MS)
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
