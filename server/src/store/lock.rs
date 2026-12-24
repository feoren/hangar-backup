//! The lock period: no backup is deleted before it is so many days old, by nobody and nothing (ADR
//! 0007). The view `snapshot_locks` says until when, [`LockClock::hold`] asks it in the transaction
//! that deletes, and triggers stop whatever did not ask.
//!
//! The days are counted by a clock of their own. It goes by [`Instant`], never by the clock of the
//! system: setting that one forward must not free a backup. A crash only makes it slower, as it goes
//! on from where it was last saved.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use hangar_backup_protocol::people::{Deed, LockLowering, LockStatus, MAX_LOCK_DAYS};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, SqlitePool};

use super::{Store, StoreError};
use crate::activity::note;
use crate::clock::now_ms;
use crate::confirmed::Confirmed;
use crate::person::Person;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Counted for the time the server was off: nobody knows how long that was.
const MAX_OFF_MS: i64 = DAY_MS;
/// The clock of the system may drift and be set right by so much without a word.
const MAX_DRIFT_MS: i64 = DAY_MS;
/// After a jump the next one is not told for so long: a clock that goes back and forth would send a
/// notice every minute.
const JUMP_REST_MS: i64 = DAY_MS / 4;

/// How long backups are locked, and the shorter period that waits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Period {
    pub days: Option<u16>,
    #[sqlx(flatten)]
    pub lowering: Lowering,
}

/// Without `from_ms` none was asked for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Lowering {
    #[sqlx(rename = "lowering_days")]
    pub days: Option<u16>,
    /// By the clock of the period.
    #[sqlx(rename = "lowering_from_ms")]
    pub from_ms: Option<i64>,
}

/// Off is no days.
fn count(days: Option<u16>) -> u16 {
    days.unwrap_or(0)
}

impl Period {
    /// With a lowering in force that has waited long enough.
    fn at(self, clock_ms: i64) -> Self {
        match self.lowering.from_ms {
            Some(from) if from <= clock_ms => Self {
                days: self.lowering.days,
                lowering: Lowering::default(),
            },
            _ => self,
        }
    }

    /// After somebody asked for `days`. A longer period holds at once. A shorter one waits until the
    /// present one has passed, and asking again never makes that wait shorter.
    fn asked(self, days: Option<u16>, clock_ms: i64) -> Self {
        let now = self.at(clock_ms);
        if count(days) >= count(now.days) {
            return Self {
                days,
                lowering: Lowering::default(),
            };
        }
        if now.lowering.from_ms.is_some() && now.lowering.days == days {
            return now;
        }
        Self {
            days: now.days,
            lowering: Lowering {
                days,
                from_ms: Some(clock_ms + i64::from(count(now.days)) * DAY_MS),
            },
        }
    }

    /// What was done by asking for a period that turned `self` into `after`; `None` when nothing.
    fn deed(self, after: Self) -> Option<Deed> {
        if count(after.days) > count(self.days) {
            Some(Deed::LockRaised)
        } else if after.lowering == self.lowering {
            None
        } else if after.lowering.from_ms.is_some() {
            Some(Deed::LockLowering)
        } else {
            Some(Deed::LockLoweringWithdrawn)
        }
    }

    /// Of two that should be the same, the one of the database and the one beside it: one of them is
    /// older. The longer period counts, and a shorter one waits only when both know of it.
    pub(super) fn safest(self, other: Self, clock_ms: i64) -> Self {
        let (one, other) = (self.at(clock_ms), other.at(clock_ms));
        if one == other {
            return one;
        }
        Self {
            days: match count(one.days) >= count(other.days) {
                true => one.days,
                false => other.days,
            },
            lowering: Lowering::default(),
        }
    }
}

/// What stands behind the wish for another period.
enum Asked<'a> {
    Trusted,
    /// A session alone, which is enough for a shorter one.
    Session,
    Confirmed(&'a Confirmed),
}

/// What somebody wants to delete.
#[derive(Debug, Clone, Copy)]
pub enum Going {
    Snapshot(i64),
    /// With all its backups.
    Job(i64),
    Device(i64),
}

/// The clock of the lock period, in milliseconds.
pub struct LockClock {
    /// Where it was at `begin`.
    from_ms: i64,
    begin: Instant,
    /// How far the clock of the system was ahead of `begin` when that was last looked at.
    offset_ms: Mutex<i64>,
}

impl LockClock {
    /// Goes on from what was saved. `wall_ms` is the clock of the system.
    pub(super) async fn open(pool: &SqlitePool, wall_ms: i64) -> Result<Self, StoreError> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let (clock_ms, saved_wall_ms): (i64, i64) =
            sqlx::query_as("SELECT clock_ms, saved_wall_ms FROM lock_state")
                .fetch_one(&mut *tx)
                .await?;
        let off_ms = wall_ms.saturating_sub(saved_wall_ms).clamp(0, MAX_OFF_MS);
        let clock = Self {
            from_ms: clock_ms.saturating_add(off_ms),
            begin: Instant::now(),
            offset_ms: Mutex::new(wall_ms),
        };
        // At once, or the time it was off would count again after the next start.
        clock.save(&mut tx, wall_ms).await?;
        tx.commit().await?;
        Ok(clock)
    }

    fn elapsed_ms(&self) -> i64 {
        i64::try_from(self.begin.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    pub fn now_ms(&self) -> i64 {
        self.from_ms.saturating_add(self.elapsed_ms())
    }

    /// Notes how far the clock is and gives that back.
    pub(super) async fn save(
        &self,
        tx: &mut SqliteConnection,
        wall_ms: i64,
    ) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar(
            "UPDATE lock_state SET clock_ms = MAX(clock_ms, ?), saved_wall_ms = ? RETURNING clock_ms",
        )
        .bind(self.now_ms())
        .bind(wall_ms)
        .fetch_one(tx)
        .await
    }

    /// Whether the clock of the system jumped since the last time this was asked, also in many small
    /// steps.
    fn jumped(&self, wall_ms: i64) -> bool {
        let offset_ms = wall_ms.saturating_sub(self.elapsed_ms());
        let mut last = self
            .offset_ms
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let jumped = offset_ms.saturating_sub(*last).saturating_abs() > MAX_DRIFT_MS;
        if jumped {
            *last = offset_ms;
        }
        jumped
    }

    /// Those of `snapshots` that are not locked.
    pub(super) async fn unlocked(
        &self,
        connection: &mut SqliteConnection,
        snapshots: Vec<i64>,
    ) -> Result<Vec<i64>, sqlx::Error> {
        if snapshots.is_empty() {
            return Ok(snapshots);
        }
        let locked: HashSet<i64> =
            sqlx::query_scalar("SELECT run_id FROM snapshot_locks WHERE until_ms > ?")
                .bind(self.now_ms())
                .fetch_all(connection)
                .await?
                .into_iter()
                .collect();
        let free = snapshots.into_iter().filter(|id| !locked.contains(id));
        Ok(free.collect())
    }

    /// Until when (seconds since 1970) what is to go is locked, `None` when it may. Part of the
    /// transaction that deletes it.
    pub async fn hold(
        &self,
        tx: &mut SqliteConnection,
        going: Going,
    ) -> Result<Option<i64>, sqlx::Error> {
        let clock_ms = self.save(&mut *tx, now_ms()).await?;
        let (of, id) = match going {
            Going::Snapshot(id) => (
                "SELECT MAX(until_ms) FROM snapshot_locks WHERE run_id = ?",
                id,
            ),
            Going::Job(id) => (
                "SELECT MAX(until_ms) FROM snapshot_locks WHERE job_id = ?",
                id,
            ),
            Going::Device(id) => (
                "SELECT MAX(until_ms) FROM snapshot_locks WHERE device_id = ?",
                id,
            ),
        };
        let until_ms: Option<i64> = sqlx::query_scalar(of).bind(id).fetch_one(tx).await?;
        Ok(until_ms
            .filter(|until| *until > clock_ms)
            .map(|until| wall_seconds(until, clock_ms)))
    }

    /// The time of the clock on the wall (seconds) for one of this clock that lies ahead.
    pub fn until(&self, until_ms: Option<i64>) -> Option<i64> {
        let clock_ms = self.now_ms();
        until_ms
            .filter(|until| *until > clock_ms)
            .map(|until| wall_seconds(until, clock_ms))
    }
}

/// Now and the rest, never too early.
fn wall_seconds(until_ms: i64, clock_ms: i64) -> i64 {
    let wall_ms = now_ms().saturating_add(until_ms - clock_ms);
    wall_ms.saturating_add(999).div_euclid(1000)
}

/// Whether a period can be had.
fn is_period(days: Option<u16>) -> bool {
    days.is_none_or(|days| (1..=MAX_LOCK_DAYS).contains(&days))
}

pub(super) async fn stored(connection: &mut SqliteConnection) -> Result<Period, sqlx::Error> {
    sqlx::query_as("SELECT days, lowering_days, lowering_from_ms FROM lock_state")
        .fetch_one(connection)
        .await
}

/// `told`: whether the notices need not say anything about the lowering.
pub(super) async fn store(
    tx: &mut SqliteConnection,
    period: Period,
    told: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE lock_state SET days = ?, lowering_days = ?, lowering_from_ms = ?, lowering_told = ?",
    )
    .bind(period.days)
    .bind(period.lowering.days)
    .bind(period.lowering.from_ms)
    .bind(told)
    .execute(tx)
    .await?;
    Ok(())
}

/// Notes what the admin did to the period, in the transaction that does it.
async fn note_period(
    tx: &mut SqliteConnection,
    before: Period,
    after: Period,
) -> Result<(), sqlx::Error> {
    let Some(deed) = before.deed(after) else {
        return Ok(());
    };
    if deed == Deed::LockRaised {
        sqlx::query("UPDATE lock_state SET raise_told = 0")
            .execute(&mut *tx)
            .await?;
    }
    note(tx, Person::Admin, deed, None, None, now_ms()).await
}

impl Store {
    /// Those of `snapshots` that are not locked, to do nothing at all for one that is. Whether each
    /// may go is asked again when it goes.
    pub async fn unlocked(&self, snapshots: &[i64]) -> Result<Vec<i64>, StoreError> {
        let mut connection = self.db.pool.acquire().await?;
        let free = self
            .lock_clock
            .unlocked(&mut connection, snapshots.to_vec());
        Ok(free.await?)
    }

    pub async fn lock_status(&self) -> Result<LockStatus, StoreError> {
        let mut tx = self.db.pool.begin().await?;
        let clock_ms = self.lock_clock.now_ms();
        let period = stored(&mut tx).await?.at(clock_ms);
        let locked: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM snapshot_locks WHERE until_ms > ?")
                .bind(clock_ms)
                .fetch_one(&mut *tx)
                .await?;
        Ok(LockStatus {
            days: period.days,
            lowering: period.lowering.from_ms.map(|from_ms| LockLowering {
                days: period.lowering.days,
                from: wall_seconds(from_ms, clock_ms),
            }),
            locked: locked.unsigned_abs(),
        })
    }

    /// Asks for another period; `None` turns it off. For whoever answers for it, not for a request:
    /// see [`Store::set_lock_unconfirmed`] and [`Store::set_lock_confirmed`].
    pub async fn set_lock(&self, days: Option<u16>) -> Result<LockStatus, StoreError> {
        self.ask_for(days, Asked::Trusted).await
    }

    /// The same once the password was shown again; [`StoreError::LockUnconfirmed`] when that does not
    /// count any more.
    pub async fn set_lock_confirmed(
        &self,
        days: Option<u16>,
        confirmed: &Confirmed,
    ) -> Result<LockStatus, StoreError> {
        self.ask_for(days, Asked::Confirmed(confirmed)).await
    }

    /// The same, but [`StoreError::LockUnconfirmed`] for a longer period than the one in force: that
    /// cannot be taken back, so a session alone is not enough for it.
    pub async fn set_lock_unconfirmed(&self, days: Option<u16>) -> Result<LockStatus, StoreError> {
        self.ask_for(days, Asked::Session).await
    }

    async fn ask_for(&self, days: Option<u16>, asked: Asked<'_>) -> Result<LockStatus, StoreError> {
        if !is_period(days) {
            return Err(StoreError::LockDays);
        }
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        let clock_ms = self.lock_clock.save(&mut tx, now_ms()).await?;
        let before = stored(&mut tx).await?;
        let allowed = match asked {
            Asked::Trusted => true,
            Asked::Confirmed(confirmed) => confirmed.holds(&mut tx).await?,
            Asked::Session => count(days) <= count(before.at(clock_ms).days),
        };
        if !allowed {
            return Err(StoreError::LockUnconfirmed);
        }
        let after = before.asked(days, clock_ms);
        self.change_period(&mut tx, before, after).await?;
        note_period(&mut tx, before.at(clock_ms), after).await?;
        tx.commit().await?;
        self.lock_status().await
    }

    /// The present period stays. Fine when nothing was asked for, too.
    pub async fn withdraw_lowering(&self) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        let clock_ms = self.lock_clock.save(&mut tx, now_ms()).await?;
        let before = stored(&mut tx).await?;
        let now = before.at(clock_ms);
        let after = Period {
            lowering: Lowering::default(),
            ..now
        };
        self.change_period(&mut tx, before, after).await?;
        note_period(&mut tx, now, after).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Saves the clock, brings a lowering into force that has waited long enough, and notes a jump of
    /// the clock of the system, which says `wall_ms`.
    pub async fn keep_lock_clock(&self, wall_ms: i64) -> Result<(), StoreError> {
        let jumped = self.lock_clock.jumped(wall_ms);
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        let clock_ms = self.lock_clock.save(&mut tx, wall_ms).await?;
        if jumped {
            eprintln!("warning: the clock of the system jumped by more than a day");
            sqlx::query(
                "UPDATE lock_state SET jumped_ms = ?1, jump_told = 0
                 WHERE jumped_ms IS NULL OR jumped_ms <= ?1 - ?2",
            )
            .bind(clock_ms)
            .bind(JUMP_REST_MS)
            .execute(&mut *tx)
            .await?;
        }
        let before = stored(&mut tx).await?;
        self.change_period(&mut tx, before, before.at(clock_ms))
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Beside the database first: when the server ends before the commit, the two differ, and the
    /// next start takes the longer period, see [`Period::safest`].
    async fn change_period(
        &self,
        tx: &mut SqliteConnection,
        before: Period,
        after: Period,
    ) -> Result<(), StoreError> {
        if before == after {
            return Ok(());
        }
        store(tx, after, after.lowering.from_ms.is_none()).await?;
        self.write_safeguards(tx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000 * DAY_MS;

    fn period(days: Option<u16>, lowering: Option<(Option<u16>, i64)>) -> Period {
        Period {
            days,
            lowering: lowering.map_or_else(Lowering::default, |(days, from_ms)| Lowering {
                days,
                from_ms: Some(from_ms),
            }),
        }
    }

    #[test]
    fn a_longer_period_holds_at_once_and_a_shorter_one_waits() {
        let off = Period::default();
        let month = off.asked(Some(30), NOW);
        assert_eq!(month, period(Some(30), None));
        assert_eq!(month.asked(Some(30), NOW), month);
        assert_eq!(off.asked(None, NOW), off);
        for shorter in [Some(7), None] {
            let waits = month.asked(shorter, NOW);
            assert_eq!(waits, period(Some(30), Some((shorter, NOW + 30 * DAY_MS))));
            assert_eq!(waits.at(NOW + 30 * DAY_MS - 1), waits);
            assert_eq!(waits.at(NOW + 30 * DAY_MS), period(shorter, None));
        }
    }

    #[test]
    fn a_second_request_never_shortens_the_wait() {
        let waits = period(Some(30), None).asked(Some(7), NOW);
        let later = NOW + 20 * DAY_MS;
        assert_eq!(waits.asked(Some(7), later), waits, "the same again");
        for days in [Some(1), None, Some(20)] {
            let again = waits.asked(days, later);
            assert_eq!(again, period(Some(30), Some((days, later + 30 * DAY_MS))));
        }
        for days in [30, 60] {
            assert_eq!(waits.asked(Some(days), later), period(Some(days), None));
        }
        // It is in force by then, so 20 days are longer.
        let over = NOW + 31 * DAY_MS;
        assert_eq!(waits.asked(Some(20), over), period(Some(20), None));
    }

    #[test]
    fn of_two_that_differ_the_longer_period_counts() {
        let month = period(Some(30), None);
        let waits = month.asked(None, NOW);
        assert_eq!(waits.safest(waits, NOW), waits);
        assert_eq!(waits.safest(month, NOW), month);
        assert_eq!(month.safest(waits, NOW), month);
        assert_eq!(month.safest(Period::default(), NOW), month);
        assert_eq!(Period::default().safest(month, NOW), month);
        // One of the two has not noted yet that it is in force.
        let over = NOW + 30 * DAY_MS;
        assert_eq!(waits.safest(Period::default(), over), Period::default());
        let other = period(Some(30), Some((None, NOW)));
        assert_eq!(waits.safest(other, NOW - 1), month);
    }

    #[test]
    fn a_jump_is_seen_once_also_in_small_steps() {
        let wall_ms = NOW;
        let clock = LockClock {
            from_ms: 5,
            begin: Instant::now(),
            offset_ms: Mutex::new(wall_ms),
        };
        assert!(!clock.jumped(wall_ms + DAY_MS / 2));
        assert!(!clock.jumped(wall_ms - DAY_MS / 2));
        for jump in [DAY_MS * 5 / 4, 0] {
            assert!(!clock.jumped(wall_ms + DAY_MS * 3 / 4));
            assert!(clock.jumped(wall_ms + jump));
            assert!(!clock.jumped(wall_ms + jump));
        }
        assert!(
            clock.now_ms() < 5 + DAY_MS / 24,
            "none of it moved the clock"
        );
    }
}
