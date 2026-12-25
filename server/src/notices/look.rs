//! What is wrong now, compared with what was wrong before.

use std::collections::{HashMap, HashSet};

use hangar_backup_protocol::watch::{NoticeChannel, NoticeEvent};
use hangar_backup_protocol::{JobSettings, RunState, Schedule};
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::json;
use sha2::Sha256;

use super::former::put;
use super::news::{is_told, untold};
use super::send::is_urgent;
use super::weekly::Figures;
use super::{Disk, NoticeError, Notices, DAY_MS};
use crate::commands::trials::UNTRIED_IS_WRONG;
use crate::drill::{self, Due};
use crate::jobs::{longest_wait_ms, runs_by_itself};
use crate::names::{from_json, is_whole, name, parse};
use crate::server_update::{self, Newer};
use crate::store::{still_stands, use_holds};

/// A second copy that cannot be reached for a moment is no news.
const COPY_GRACE_MS: i64 = 60 * 60 * 1000;
/// From one beginning of the same trouble that is told to the next: a device can end its runs one way
/// and the other as often as it likes.
const AGAIN_MS: i64 = 6 * 60 * 60 * 1000;
const GIB: u64 = 1024 * 1024 * 1024;

/// What a round found about one possible trouble.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Wrong,
    /// Less than that, which is told in other words: nobody could look for some time, or a backup has
    /// every file and only a warning. Known trouble stays known.
    Milder,
    /// Wrong, and since the last time that was told there is one more.
    Again,
    /// Fine again; worth a word when it was wrong before.
    Fine,
    /// Nobody asks about it any more, such as a job that was switched off.
    Moot,
    /// Not to be said right now; what was known stays.
    Unknown,
}

/// The job, the device for an event [`is_about_device`], or 0 for the server itself.
type Subject = i64;

fn is_about_device(event: NoticeEvent) -> bool {
    matches!(
        event,
        NoticeEvent::QuotaNear | NoticeEvent::RescueCode | NoticeEvent::RescueUsed
    )
}

/// Kept in the table `concerns`, under the same name.
fn is_concern(event: NoticeEvent) -> bool {
    matches!(event, NoticeEvent::FolderEmpty | NoticeEvent::NothingNew)
}

#[derive(sqlx::FromRow)]
struct JobRow {
    id: i64,
    device_name: String,
    device_paused: bool,
    settings: String,
    scheduled_ms: i64,
    last_state: Option<String>,
    /// Whether every file of it is in the backup.
    last_whole: Option<bool>,
    last_good_ms: Option<i64>,
    alarmed: bool,
    /// One of the open alarms was not told yet.
    alarmed_anew: bool,
    /// The same of a folder that is suddenly empty and of nothing new for weeks.
    emptied: bool,
    emptied_anew: bool,
    still: bool,
    still_anew: bool,
    /// How the last trial went, and how often in a row it could not be made; without one nobody knows.
    trial: Option<String>,
    trial_untried_times: Option<i64>,
}

/// What one notice says.
#[derive(Clone)]
pub(super) struct Notice {
    pub(super) event: NoticeEvent,
    pub(super) over: bool,
    pub(super) device: Option<String>,
    pub(super) job: Option<String>,
    pub(super) member: Option<String>,
    pub(super) at_ms: i64,
    /// How long a job that is overdue may go without a backup.
    pub(super) days: Option<i64>,
    pub(super) trial: bool,
    /// The trial restores could not be made instead of having gone wrong, or the backup with
    /// warnings has every file.
    pub(super) milder: bool,
    /// The backups of the device are paused.
    pub(super) paused: bool,
    /// The figures of a weekly report.
    pub(super) report: Option<Figures>,
}

/// A device with a limit.
#[derive(sqlx::FromRow)]
struct QuotaRow {
    id: i64,
    name: String,
    quota_bytes: i64,
    used_bytes: i64,
    holds: bool,
}

/// What the lock period has to say.
#[derive(sqlx::FromRow)]
struct LockRow {
    lowering: bool,
    lowering_told: bool,
    raise_told: bool,
    /// Within the last day.
    jumped: bool,
    jump_told: bool,
}

/// Which device and job a notice names, and what it says about them.
struct Named {
    device: String,
    job: Option<String>,
    days: Option<i64>,
    paused: bool,
}

impl Notices {
    /// Looks at what is wrong now and puts into the outbox what is new or over.
    pub async fn look(&self, disk: Option<Disk>, now_ms: i64) -> Result<(), NoticeError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let settings = self.stored_in(&mut tx).await?;
        let known: Vec<(String, Subject, i64, bool)> =
            sqlx::query_as("SELECT event, subject, since_ms, untried FROM troubles")
                .fetch_all(&mut *tx)
                .await?;
        let mut known: HashMap<(NoticeEvent, Subject), (i64, bool)> = known
            .into_iter()
            .map(|(event, subject, since, untried)| {
                Ok(((parse(&event)?, subject), (since, untried)))
            })
            .collect::<Result<_, sqlx::Error>>()?;
        if settings.channels.is_empty() && known.is_empty() {
            once_is_told(&mut tx).await?;
            tx.commit().await?;
            return Ok(());
        }
        let jobs: Vec<JobRow> = sqlx::query_as(concat!(
            // A run that ended for a pause is made again after it.
            "SELECT jobs.id, devices.name AS device_name, settings, scheduled_ms,
               pause_since_ms IS NOT NULL AND COALESCE(pause_until_ms > ?1, 1) AS device_paused,
               (SELECT state FROM runs WHERE job_id = jobs.id
                  AND state IN ('succeeded', 'warnings', 'failed')
                  AND stopped_for IS NOT 'paused'
                ORDER BY id DESC LIMIT 1) AS last_state,
               (SELECT ",
            is_whole!(),
            "
                FROM runs WHERE job_id = jobs.id
                  AND state IN ('succeeded', 'warnings', 'failed')
                  AND stopped_for IS NOT 'paused'
                ORDER BY id DESC LIMIT 1) AS last_whole,
               (SELECT started_ms FROM runs WHERE job_id = jobs.id
                  AND state IN ('succeeded', 'warnings')
                ORDER BY id DESC LIMIT 1) AS last_good_ms,
               EXISTS (SELECT 1 FROM alarms JOIN runs ON runs.id = run_id
                       WHERE job_id = jobs.id AND dismissed_ms IS NULL) AS alarmed,
               EXISTS (SELECT 1 FROM alarms JOIN runs ON runs.id = run_id
                       WHERE job_id = jobs.id AND dismissed_ms IS NULL AND told = 0)
                 AS alarmed_anew,
               EXISTS (SELECT 1 FROM concerns WHERE job_id = jobs.id AND kind = 'folder_empty'
                       AND dismissed_ms IS NULL AND ",
            still_stands!(),
            ") AS emptied,
               EXISTS (SELECT 1 FROM concerns WHERE job_id = jobs.id AND kind = 'folder_empty'
                       AND dismissed_ms IS NULL AND told = 0 AND ",
            still_stands!(),
            ") AS emptied_anew,
               EXISTS (SELECT 1 FROM concerns WHERE job_id = jobs.id AND kind = 'nothing_new'
                       AND dismissed_ms IS NULL AND ",
            still_stands!(),
            ") AS still,
               EXISTS (SELECT 1 FROM concerns WHERE job_id = jobs.id AND kind = 'nothing_new'
                       AND dismissed_ms IS NULL AND told = 0 AND ",
            still_stands!(),
            ") AS still_anew,
               trials.outcome AS trial, untried_times AS trial_untried_times
             FROM jobs JOIN devices ON devices.id = device_id
               LEFT JOIN trials ON trials.job_id = jobs.id"
        ))
        .bind(now_ms)
        .fetch_all(&mut *tx)
        .await?;
        let mut told = told_lately(&mut tx, now_ms).await?;
        let mut found = Vec::new();
        let mut names = HashMap::new();
        for row in jobs {
            let job: JobSettings = from_json(&row.settings)?;
            let overdue_since = known
                .get(&(NoticeEvent::BackupOverdue, row.id))
                .map(|(since, _)| *since);
            for (event, state) in
                about_job(&row, &job, settings.overdue_days, overdue_since, now_ms)?
            {
                found.push(((event, row.id), state));
            }
            let limit = overdue_after_ms(&job.schedules, settings.overdue_days);
            let days = limit.map(|limit| limit / DAY_MS);
            let named = Named {
                device: row.device_name,
                job: Some(job.name),
                days,
                paused: row.device_paused,
            };
            names.insert((false, row.id), named);
        }
        let limited: Vec<QuotaRow> = sqlx::query_as(concat!(
            "SELECT id, name, quota_bytes, used_bytes, ",
            use_holds!(),
            " AS holds FROM devices WHERE quota_bytes IS NOT NULL"
        ))
        .fetch_all(&mut *tx)
        .await?;
        for row in limited {
            found.push(((NoticeEvent::QuotaNear, row.id), about_quota(&row)));
            let named = Named {
                device: row.name,
                job: None,
                days: None,
                paused: false,
            };
            names.insert((true, row.id), named);
        }
        for (event, id, name) in untold_sticks(&mut tx).await? {
            // As with a longer lock period: told in one round, and nothing ends it.
            found.push(((event, id), State::Again));
            let named = Named {
                device: name,
                job: None,
                days: None,
                paused: false,
            };
            names.insert((true, id), named);
        }
        let (damaged, copy_error_ms): (bool, Option<i64>) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM damaged_objects), error_since_ms FROM copy_state",
        )
        .fetch_one(&mut *tx)
        .await?;
        found.push((
            (NoticeEvent::StoreDamaged, 0),
            if damaged { State::Wrong } else { State::Fine },
        ));
        let copy = match copy_error_ms {
            Some(since) if now_ms - since >= COPY_GRACE_MS => State::Wrong,
            Some(_) => State::Unknown,
            None => State::Fine,
        };
        found.push(((NoticeEvent::CopyFailed, 0), copy));
        found.push(((NoticeEvent::DiskLow, 0), about_disk(disk)));
        let lock: LockRow = sqlx::query_as(
            "SELECT lowering_from_ms IS NOT NULL AS lowering, lowering_told, raise_told,
                    COALESCE(jumped_ms > clock_ms - ?, 0) AS jumped, jump_told
             FROM lock_state",
        )
        .bind(DAY_MS)
        .fetch_one(&mut *tx)
        .await?;
        let newer = match server_update::newer(&mut tx).await? {
            Newer::None => State::Moot,
            Newer::Untold => State::Again,
            // Once for each version, whoever is told of later.
            Newer::Told => State::Unknown,
        };
        found.push(((NoticeEvent::ServerUpdate, 0), newer));
        let reminded_ms = known.get(&(NoticeEvent::DrillDue, 0)).map(|known| known.0);
        let drill = match drill::due(&mut tx, now_ms).await? {
            Due::Now => State::Wrong,
            Due::Finished(at) if reminded_ms.is_some_and(|since| at >= since) => State::Fine,
            // The admin allows more days, or wants none.
            Due::Finished(_) | Due::NotYet => State::Moot,
        };
        found.push(((NoticeEvent::DrillDue, 0), drill));
        found.extend(about_lock(&lock).map(|(event, state)| ((event, 0), state)));

        for (key, state) in found {
            let (event, subject) = key;
            let wanted = !settings.channels.is_empty() && settings.events.contains(&event);
            let before = known.remove(&key).map(|(_, untried)| untried);
            let was_wrong = before.is_some();
            let state = match (state, before) {
                // Only the milder words were told so far.
                (State::Wrong, Some(true)) => State::Again,
                _ => state,
            };
            if (!wanted || state == State::Moot) && told.remove(&key) {
                forget_time(&mut tx, event, subject).await?;
            }
            let over = match (wanted, state, was_wrong) {
                // Looked at again each round, so it is told late when it stays wrong.
                (true, State::Wrong | State::Milder, false) if told.contains(&key) => continue,
                // A device can empty a folder and fill it as often as it likes.
                (true, State::Again, _) if is_concern(event) && told.contains(&key) => continue,
                (true, State::Wrong | State::Milder, false) | (true, State::Again, _) => false,
                (true, State::Fine, true) => true,
                (true, State::Unknown | State::Wrong | State::Milder, _) | (_, _, false) => {
                    continue
                }
                // Nobody wants to hear of it: switched on again later, it is told anew.
                (false, _, true) | (true, State::Moot, true) => {
                    forget(&mut tx, event, subject).await?;
                    continue;
                }
            };
            let milder = state == State::Milder || (over && before == Some(true));
            if over {
                forget(&mut tx, event, subject).await?;
            } else {
                sqlx::query(
                    "INSERT OR REPLACE INTO troubles (event, subject, since_ms, untried)
                     VALUES (?, ?, ?, ?)",
                )
                .bind(name(event)?)
                .bind(subject)
                .bind(now_ms)
                .bind(milder)
                .execute(&mut *tx)
                .await?;
                if event == NoticeEvent::MassChange {
                    sqlx::query(
                        "UPDATE alarms SET told = 1 WHERE dismissed_ms IS NULL
                         AND run_id IN (SELECT id FROM runs WHERE job_id = ?)",
                    )
                    .bind(subject)
                    .execute(&mut *tx)
                    .await?;
                }
                if is_concern(event) {
                    sqlx::query(
                        "UPDATE concerns SET told = 1
                         WHERE dismissed_ms IS NULL AND job_id = ? AND kind = ?",
                    )
                    .bind(subject)
                    .bind(name(event)?)
                    .execute(&mut *tx)
                    .await?;
                }
                let told_of = match event {
                    NoticeEvent::ServerUpdate => Some("UPDATE server_update SET told = version"),
                    NoticeEvent::LockLowering => Some("UPDATE lock_state SET lowering_told = 1"),
                    NoticeEvent::ClockJumped => Some("UPDATE lock_state SET jump_told = 1"),
                    _ => None,
                };
                if let Some(told_of) = told_of {
                    sqlx::query(told_of).execute(&mut *tx).await?;
                }
                if !is_urgent(event) {
                    sqlx::query(
                        "INSERT OR REPLACE INTO notice_times (event, subject, at_ms) VALUES (?, ?, ?)",
                    )
                    .bind(name(event)?)
                    .bind(subject)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            for channel in &settings.channels {
                let named = names.get(&(is_about_device(event), subject));
                let overdue = event == NoticeEvent::BackupOverdue && !over;
                let days = named.and_then(|named| named.days).filter(|_| overdue);
                let paused = named.is_some_and(|named| named.paused) && overdue;
                sqlx::query(
                    "INSERT INTO notice_outbox
                       (channel, event, over, device_name, job_name, created_ms, next_ms, days,
                        untried, paused)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9)",
                )
                .bind(self.channel_id(channel))
                .bind(name(event)?)
                .bind(over)
                .bind(named.map(|named| &named.device))
                .bind(named.and_then(|named| named.job.as_ref()))
                .bind(now_ms)
                .bind(days)
                .bind(milder)
                .bind(paused)
                .execute(&mut *tx)
                .await?;
            }
        }
        for news in untold(&mut tx).await? {
            if !settings.events.contains(&news.event) {
                continue;
            }
            for channel in &settings.channels {
                put(&mut tx, &self.channel_id(channel), &news, None, now_ms).await?;
            }
        }
        // Its job or device is gone, or the limit of the device, or it was told and has no end.
        for (event, subject) in known.into_keys() {
            forget(&mut tx, event, subject).await?;
        }
        once_is_told(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Where a channel leads, without what only opens it: a new password keeps what waits.
    pub(super) fn channel_id(&self, channel: &NoticeChannel) -> Vec<u8> {
        let place = match channel {
            NoticeChannel::Mail {
                host,
                port,
                from,
                to,
                ..
            } => json!(["mail", host, port, from, to]),
            NoticeChannel::Ntfy { url, topic, .. } => json!(["ntfy", url, topic]),
            NoticeChannel::Webhook { url } => json!(["webhook", url]),
        };
        let mut mac = Hmac::<Sha256>::new_from_slice(self.mac_key.as_ref())
            .expect("HMAC takes a key of any length");
        mac.update(b"hangar-backup/notice-channel/v1");
        mac.update(place.to_string().as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
}

/// The troubles that are not told again yet. Times that are over go, and so do those from the
/// future, which a wrong clock left.
async fn told_lately(
    tx: &mut sqlx::SqliteConnection,
    now_ms: i64,
) -> Result<HashSet<(NoticeEvent, Subject)>, sqlx::Error> {
    sqlx::query("DELETE FROM notice_times WHERE at_ms <= ? OR at_ms > ?")
        .bind(now_ms - AGAIN_MS)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;
    let told: Vec<(String, Subject)> = sqlx::query_as("SELECT event, subject FROM notice_times")
        .fetch_all(tx)
        .await?;
    told.into_iter()
        .map(|(event, subject)| Ok((parse(&event)?, subject)))
        .collect()
}

/// Also when nobody wanted to hear of it: a channel that is set up later has nothing to do with it.
async fn once_is_told(tx: &mut sqlx::SqliteConnection) -> Result<(), sqlx::Error> {
    for told in [
        "UPDATE lock_state SET raise_told = 1 WHERE raise_told = 0",
        "UPDATE devices SET rescue_told = 1, stick_told = 1 WHERE rescue_told = 0 OR stick_told = 0",
    ] {
        sqlx::query(told).execute(&mut *tx).await?;
    }
    is_told(tx).await
}

/// The devices, with their names, for which a rescue code was made or used that nobody was told of.
pub(super) async fn untold_sticks(
    tx: &mut sqlx::SqliteConnection,
) -> Result<Vec<(NoticeEvent, i64, String)>, sqlx::Error> {
    let mut untold = Vec::new();
    for (event, query) in [
        (
            NoticeEvent::RescueCode,
            "SELECT id, name FROM devices WHERE rescue_told = 0 ORDER BY id",
        ),
        (
            NoticeEvent::RescueUsed,
            "SELECT id, name FROM devices WHERE stick_told = 0 ORDER BY id",
        ),
    ] {
        let devices: Vec<(i64, String)> = sqlx::query_as(query).fetch_all(&mut *tx).await?;
        untold.extend(devices.into_iter().map(|(id, name)| (event, id, name)));
    }
    Ok(untold)
}

async fn forget_time(
    tx: &mut sqlx::SqliteConnection,
    event: NoticeEvent,
    subject: Subject,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM notice_times WHERE event = ? AND subject = ?")
        .bind(name(event)?)
        .bind(subject)
        .execute(tx)
        .await?;
    Ok(())
}

async fn forget(
    tx: &mut sqlx::SqliteConnection,
    event: NoticeEvent,
    subject: Subject,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM troubles WHERE event = ? AND subject = ?")
        .bind(name(event)?)
        .bind(subject)
        .execute(tx)
        .await?;
    Ok(())
}

/// How old the last good backup may get, `None` without a schedule. The setting holds for all jobs,
/// but one that is planned more rarely is given the longest time between two of its backups and a
/// day more. The icon beside the clock reckons the same way.
pub(super) fn overdue_after_ms(schedules: &[Schedule], overdue_days: u32) -> Option<i64> {
    let longest = longest_wait_ms(schedules)?;
    Some((i64::from(overdue_days) * DAY_MS).max(longest + DAY_MS))
}

fn about_job(
    row: &JobRow,
    job: &JobSettings,
    overdue_days: u32,
    overdue_since: Option<i64>,
    now_ms: i64,
) -> Result<[(NoticeEvent, State); 7], sqlx::Error> {
    let last: Option<RunState> = row.last_state.as_deref().map(parse).transpose()?;
    let (failed, gaps) = match last {
        _ if !job.enabled => (State::Moot, State::Moot),
        // A backup that failed says nothing about the files the one before could not read.
        Some(RunState::Failed) => (State::Wrong, State::Unknown),
        Some(RunState::Warnings) if row.last_whole == Some(true) => (State::Fine, State::Milder),
        Some(RunState::Warnings) => (State::Fine, State::Wrong),
        Some(_) => (State::Fine, State::Fine),
        None => (State::Unknown, State::Unknown),
    };
    // Also a job that never had one, counted from when its schedule was set.
    let last_good = row.last_good_ms.unwrap_or(0);
    let limit = overdue_after_ms(&job.schedules, overdue_days).filter(|_| runs_by_itself(job));
    let overdue = match limit {
        None => State::Moot,
        Some(limit) if now_ms - last_good.max(row.scheduled_ms) > limit => State::Wrong,
        Some(_) if overdue_since.is_some_and(|since| last_good > since) => State::Fine,
        // The admin allows more days, or set the schedule anew.
        Some(_) => State::Moot,
    };
    // Whether one is open, and whether one of them was not told yet.
    let warning = |open: bool, anew: bool| match (open, anew) {
        (_, true) => State::Again,
        (true, false) => State::Wrong,
        (false, false) => State::Fine,
    };
    Ok([
        (NoticeEvent::BackupFailed, failed),
        (NoticeEvent::BackupGaps, gaps),
        (NoticeEvent::BackupOverdue, overdue),
        (
            NoticeEvent::MassChange,
            warning(row.alarmed, row.alarmed_anew),
        ),
        (
            NoticeEvent::FolderEmpty,
            warning(row.emptied, row.emptied_anew),
        ),
        (NoticeEvent::NothingNew, warning(row.still, row.still_anew)),
        // Also of a job that is off: its backups are still what somebody counts on.
        (
            NoticeEvent::TrialFailed,
            match (row.trial.as_deref(), row.trial_untried_times) {
                (Some("wrong"), _) => State::Wrong,
                (Some("good"), _) => State::Fine,
                (_, Some(times)) if times >= UNTRIED_IS_WRONG => State::Milder,
                _ => State::Unknown,
            },
        ),
    ])
}

/// The end needs less than the beginning, so that one backup more or less does not tell both.
fn about_quota(row: &QuotaRow) -> State {
    let parts = |of: i64| i128::from(row.quota_bytes) * i128::from(of);
    let used = i128::from(row.used_bytes) * 100;
    if !row.holds {
        State::Unknown
    } else if used >= parts(80) {
        State::Wrong
    } else if used < parts(75) {
        State::Fine
    } else {
        State::Unknown
    }
}

/// All begin with [`State::Again`]: another request, or another jump, is news of its own.
fn about_lock(row: &LockRow) -> [(NoticeEvent, State); 3] {
    let lowering = match (row.lowering, row.lowering_told) {
        (true, false) => State::Again,
        (true, true) => State::Wrong,
        (false, _) => State::Fine,
    };
    // Told in one round, and nothing ends it.
    let raise = match row.raise_told {
        false => State::Again,
        true => State::Moot,
    };
    let jump = match (row.jumped, row.jump_told) {
        (true, false) => State::Again,
        (true, true) => State::Wrong,
        // Nothing ends it that is worth a word.
        (false, _) => State::Moot,
    };
    [
        (NoticeEvent::LockLowering, lowering),
        (NoticeEvent::LockRaised, raise),
        (NoticeEvent::ClockJumped, jump),
    ]
}

fn about_disk(disk: Option<Disk>) -> State {
    let Some(Disk { free, total }) = disk else {
        return State::Unknown;
    };
    // The end needs a little more than the beginning, or a disk at the limit would tell both all
    // the time.
    if free < total / 10 || free < 10 * GIB {
        State::Wrong
    } else if free > total / 100 * 12 && free > 12 * GIB {
        State::Fine
    } else {
        State::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_at_the_limit_does_not_go_back_and_forth() {
        let state = |free: u64, total: u64| {
            about_disk(Some(Disk {
                free: free * GIB,
                total: total * GIB,
            }))
        };
        assert_eq!(state(99, 1000), State::Wrong);
        assert_eq!(state(110, 1000), State::Unknown);
        assert_eq!(state(130, 1000), State::Fine);
        assert_eq!(state(9, 20), State::Wrong);
        assert_eq!(state(11, 20), State::Unknown);
        assert_eq!(state(13, 20), State::Fine);
        assert_eq!(about_disk(None), State::Unknown);
    }
}
