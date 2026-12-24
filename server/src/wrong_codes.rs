//! Counts wrong codes of the second factor behind a right password. [`crate::attempts`] counts by
//! address and forgets with a restart; whoever knows the password and has many addresses could try
//! hundreds of codes an hour that way. This count is one for each person, rests in the database and
//! makes the pauses longer and longer.
//!
//! The browsers a person signed in with before have a count of their own: the pause that somebody
//! with the password causes must not keep the person out. From elsewhere a recovery code still lets
//! them in, which is too long to be guessed and so is not counted here.

use sqlx::{SqliteConnection, SqlitePool};

use crate::activity::{more_wrong_codes, note_missing_code};
use crate::person::Person;

/// So many are nothing but typing errors. The one after them waits, and the admin is told.
pub const FREE: i64 = 5;
const MINUTE_MS: i64 = 60 * 1000;
const MAX_PAUSE_MS: i64 = 60 * MINUTE_MS;
/// After so long without a wrong one the count begins anew: eleven within the first two hours and
/// then one an hour are at most 35 a day.
const REST_MS: i64 = 24 * MAX_PAUSE_MS;
/// So long somebody may look for the phone.
const ABANDONED_MS: i64 = 10 * MINUTE_MS;

/// Whose codes, and from where.
#[derive(Debug, Clone, Copy)]
pub struct Line {
    pub who: Person,
    /// From a browser this person signed in with before.
    pub known: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    wrong: i64,
    last_ms: i64,
    until_ms: i64,
    entry: Option<i64>,
    entry_ms: Option<i64>,
}

impl Row {
    /// Also after the clock was set back, or nobody could sign in until it caught up.
    fn is_over(&self, now_ms: i64) -> bool {
        !(self.last_ms..self.last_ms + REST_MS).contains(&now_ms)
    }
}

/// How long nothing is looked at after so many wrong ones.
fn pause_ms(wrong: i64) -> i64 {
    match wrong - FREE {
        ..0 => 0,
        more => (MINUTE_MS << more.min(6)).min(MAX_PAUSE_MS),
    }
}

async fn row(tx: &mut SqliteConnection, line: Line) -> Result<Option<Row>, sqlx::Error> {
    sqlx::query_as(
        "SELECT wrong, last_ms, until_ms, entry, entry_ms FROM wrong_codes
         WHERE member_id IS ? AND known = ?",
    )
    .bind(line.who.member_id())
    .bind(line.known)
    .fetch_optional(tx)
    .await
}

/// Seconds until the next code is looked at.
pub async fn paused(
    tx: &mut SqliteConnection,
    line: Line,
    now_ms: i64,
) -> Result<Option<u64>, sqlx::Error> {
    let row = row(tx, line).await?.filter(|row| !row.is_over(now_ms));
    let left = row.map_or(0, |row| row.until_ms - now_ms);
    Ok((left > 0).then(|| u64::try_from(left / 1000).unwrap_or(0) + 1))
}

/// The password was right and no code came with it, or one that nobody guesses.
pub async fn asked(tx: &mut SqliteConnection, line: Line, now_ms: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO wrong_codes (member_id, known, last_ms, asked_ms) VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT DO UPDATE SET asked_ms = COALESCE(asked_ms, excluded.asked_ms)",
    )
    .bind(line.who.member_id())
    .bind(line.known)
    .bind(now_ms)
    .execute(tx)
    .await?;
    Ok(())
}

/// Part of the transaction that looked at the code, so many at once are counted one by one.
pub async fn failed(tx: &mut SqliteConnection, line: Line, now_ms: i64) -> Result<(), sqlx::Error> {
    let before = row(&mut *tx, line).await?;
    let current = before.filter(|row| !row.is_over(now_ms));
    let wrong = current.as_ref().map_or(0, |row| row.wrong) + 1;
    let entry = current.and_then(|row| row.entry.zip(row.entry_ms));
    let entry = entry.filter(|(_, at)| (*at..*at + REST_MS).contains(&now_ms));
    let entry = match entry {
        Some((entry, at)) => {
            more_wrong_codes(&mut *tx, entry).await?;
            Some((entry, at))
        }
        None if wrong >= FREE => {
            let made = note_missing_code(&mut *tx, line.who, wrong, now_ms).await?;
            Some((made, now_ms))
        }
        None => None,
    };
    let (entry, entry_ms) = entry.unzip();
    sqlx::query(
        "INSERT INTO wrong_codes
           (member_id, known, wrong, last_ms, until_ms, asked_ms, entry, entry_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?6, ?7)
         ON CONFLICT DO UPDATE SET wrong = ?3, last_ms = ?4, until_ms = ?5,
           asked_ms = COALESCE(asked_ms, ?4), entry = ?6, entry_ms = ?7",
    )
    .bind(line.who.member_id())
    .bind(line.known)
    .bind(wrong)
    .bind(now_ms)
    .bind(now_ms + pause_ms(wrong))
    .bind(entry)
    .bind(entry_ms)
    .execute(tx)
    .await?;
    Ok(())
}

/// A code was right.
pub async fn succeeded(tx: &mut SqliteConnection, line: Line) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM wrong_codes WHERE member_id IS ? AND known = ?")
        .bind(line.who.member_id())
        .bind(line.known)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whoever knew the password knows it no more, or no code is asked for any more.
pub async fn forget(tx: &mut SqliteConnection, who: Person) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM wrong_codes WHERE member_id IS ?")
        .bind(who.member_id())
        .execute(tx)
        .await?;
    Ok(())
}

/// Notes each right password that no right code followed, with the wrong ones there were.
pub async fn note_abandoned(pool: &SqlitePool, now_ms: i64) -> Result<(), sqlx::Error> {
    let before = now_ms - ABANDONED_MS;
    let some: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM wrong_codes WHERE asked_ms <= ?)")
            .bind(before)
            .fetch_one(pool)
            .await?;
    if !some {
        return Ok(());
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let abandoned: Vec<(Option<i64>, i64, bool)> = sqlx::query_as(
        "SELECT member_id, wrong, COALESCE(entry_ms > ?2, 0) FROM wrong_codes WHERE asked_ms <= ?1",
    )
    .bind(before)
    .bind(now_ms - REST_MS)
    .fetch_all(&mut *tx)
    .await?;
    for (member, wrong, counted) in abandoned {
        // Else the entry that counts them says it already.
        if !counted {
            note_missing_code(&mut tx, Person::from_member_id(member), wrong, now_ms).await?;
        }
    }
    sqlx::query("UPDATE wrong_codes SET asked_ms = NULL WHERE asked_ms <= ?")
        .bind(before)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever tries again the moment each pause is over, without end.
    #[test]
    fn a_day_has_room_for_few_guesses() {
        let day = 24 * MAX_PAUSE_MS;
        let (mut at, mut wrong) = (0, 0);
        while at < day {
            wrong += 1;
            at += pause_ms(wrong);
        }
        assert!((20..=35).contains(&wrong), "{wrong}");
        assert_eq!(pause_ms(FREE - 1), 0);
        assert_eq!(pause_ms(FREE), MINUTE_MS);
        assert_eq!(pause_ms(i64::MAX), MAX_PAUSE_MS);
    }
}
