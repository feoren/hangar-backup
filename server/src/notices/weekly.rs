//! The report of the week: how the backups of each computer went, and how the store stands. It names
//! computers and jobs, never a file.
//!
//! The time it was last made for stands beside the outbox and changes in one transaction with it, so
//! no week gets two reports and none is lost to a restart.

use std::fmt::Write as _;

use hangar_backup_protocol::ease::WeeklyReport;
use hangar_backup_protocol::watch::{NoticeEvent, NoticeTest};
use hangar_backup_protocol::JobSettings;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::look::{overdue_after_ms, Notice};
use super::texts::Texts;
use super::{NoticeError, Notices, DAY_MS};
use crate::clock::Civil;
use crate::jobs::runs_by_itself;
use crate::names::{from_json, is_whole, name, to_json};
use crate::outgoing::Outgoing;

const HOUR_MS: i64 = 60 * 60 * 1000;
const MINUTE_MS: i64 = 60 * 1000;
const WEEK_MS: i64 = 7 * DAY_MS;
/// A report the server was off for is made up for that long.
const LATE_MS: i64 = 2 * DAY_MS;
/// The clocks of the world are at most 14 hours off UTC.
const MAX_OFFSET_MINUTES: i32 = 14 * 60;
/// Behind the computers that did not fit.
const MORE_ROOM: usize = 32;

/// How the second copy stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyFigure {
    Off,
    Kept {
        /// When it last held every backup there was.
        complete_ms: Option<i64>,
        failing: bool,
    },
    Unknown,
}

/// What a report says, without its words: those come with the language when it is sent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Figures {
    offset_minutes: i32,
    devices: Vec<DeviceFigures>,
    stored_bytes: Option<i64>,
    /// Since a week before.
    grown_bytes: Option<i64>,
    checked_ms: Option<i64>,
    damaged: bool,
    copy: CopyFigure,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DeviceFigures {
    name: String,
    good: i64,
    gaps: i64,
    failed: i64,
    newest_ms: Option<i64>,
    /// The names of the jobs.
    overdue: Vec<String>,
    paused: bool,
}

pub(super) fn is_plan(weekly: &WeeklyReport) -> bool {
    (1..=7).contains(&weekly.weekday)
        && weekly.hour < 24
        && (-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&weekly.offset_minutes)
}

/// The last time up to now the plan names.
fn last_time(weekly: &WeeklyReport, now_ms: i64) -> i64 {
    let offset_ms = i64::from(weekly.offset_minutes) * MINUTE_MS;
    // The first day of 1970 was a Thursday, so the first Monday the fifth.
    let in_week =
        4 * DAY_MS + (i64::from(weekly.weekday) - 1) * DAY_MS + i64::from(weekly.hour) * HOUR_MS
            - offset_ms;
    now_ms - (now_ms - in_week).rem_euclid(WEEK_MS)
}

/// A new plan begins now: a time before it was set gets no report.
pub(super) async fn plan(tx: &mut SqliteConnection, now_ms: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE weekly_state SET planned_ms = ?")
        .bind(now_ms)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether the report for that time is still to be made.
async fn is_owed(
    connection: &mut SqliteConnection,
    due_ms: i64,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let (sent_ms, planned_ms): (i64, i64) =
        sqlx::query_as("SELECT sent_ms, planned_ms FROM weekly_state")
            .fetch_one(connection)
            .await?;
    // A time from the future is of a clock that was wrong. After a change of the plan the next
    // report may come a little early, but not two within half a week.
    let sent = sent_ms <= now_ms && due_ms - sent_ms < WEEK_MS / 2;
    let before_plan = planned_ms <= now_ms && due_ms <= planned_ms;
    Ok(!sent && !before_plan && now_ms - due_ms <= LATE_MS)
}

impl Notices {
    /// The time a report is due for that was not made yet.
    pub async fn weekly_due(&self, now_ms: i64) -> Result<Option<i64>, NoticeError> {
        let Some(weekly) = self.stored().await?.weekly else {
            return Ok(None);
        };
        let due_ms = last_time(&weekly, now_ms);
        let mut connection = self.pool.acquire().await?;
        let owed = is_owed(&mut connection, due_ms, now_ms).await?;
        Ok(owed.then_some(due_ms))
    }

    /// Puts the report for that time into the outbox, once.
    pub async fn report_week(
        &self,
        due_ms: i64,
        copy: CopyFigure,
        now_ms: i64,
    ) -> Result<(), NoticeError> {
        let settings = self.stored().await?;
        let Some(weekly) = settings.weekly else {
            return Ok(());
        };
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !is_owed(&mut tx, due_ms, now_ms).await? {
            return Ok(());
        }
        let days = settings.overdue_days;
        let figures = figures(&mut tx, days, weekly.offset_minutes, copy, now_ms).await?;
        let figures = to_json(&figures)?;
        for channel in &settings.channels {
            sqlx::query(
                "INSERT INTO notice_outbox (channel, event, over, created_ms, next_ms, report)
                 VALUES (?1, ?2, 0, ?3, ?3, ?4)",
            )
            .bind(self.channel_id(channel))
            .bind(name(NoticeEvent::Weekly)?)
            .bind(now_ms)
            .bind(&figures)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("UPDATE weekly_state SET sent_ms = ?")
            .bind(due_ms)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Sends the report of the last 7 days through every saved channel now. The one of the week
    /// still comes.
    pub async fn test_weekly(
        &self,
        out: &Outgoing,
        copy: CopyFigure,
        now_ms: i64,
    ) -> Result<NoticeTest, NoticeError> {
        let settings = self.stored().await?;
        let offset = settings.weekly.map_or(0, |weekly| weekly.offset_minutes);
        let mut tx = self.pool.begin().await?;
        let figures = figures(&mut tx, settings.overdue_days, offset, copy, now_ms).await?;
        drop(tx);
        let notice = Notice {
            event: NoticeEvent::Weekly,
            over: false,
            device: None,
            job: None,
            member: None,
            at_ms: now_ms,
            days: None,
            trial: true,
            milder: false,
            paused: false,
            report: Some(figures),
        };
        Ok(self.try_out(out, settings, notice, now_ms).await)
    }
}

#[derive(sqlx::FromRow)]
struct DeviceRow {
    id: i64,
    name: String,
    paused: bool,
    good: i64,
    gaps: i64,
    failed: i64,
    newest_ms: Option<i64>,
}

async fn figures(
    connection: &mut SqliteConnection,
    overdue_days: u32,
    offset_minutes: i32,
    copy: CopyFigure,
    now_ms: i64,
) -> Result<Figures, sqlx::Error> {
    let since_ms = now_ms - WEEK_MS;
    let rows: Vec<DeviceRow> = sqlx::query_as(concat!(
        "SELECT devices.id, name,
           pause_since_ms IS NOT NULL AND COALESCE(pause_until_ms > ?1, 1) AS paused,
           COALESCE(SUM(state IN ('succeeded', 'warnings') AND whole), 0) AS good,
           COALESCE(SUM(state IN ('succeeded', 'warnings') AND NOT whole), 0) AS gaps,
           COALESCE(SUM(state = 'failed' AND stopped_for IS NOT 'paused'), 0) AS failed,
           (SELECT MAX(started_ms) FROM runs WHERE device_id = devices.id
              AND state IN ('succeeded', 'warnings')) AS newest_ms
         FROM devices LEFT JOIN
           (SELECT device_id AS of_device, state, stopped_for, ",
        is_whole!(),
        " AS whole FROM runs WHERE finished_ms > ?2 AND finished_ms <= ?1)
           ON of_device = devices.id
         GROUP BY devices.id ORDER BY name COLLATE NOCASE, devices.id"
    ))
    .bind(now_ms)
    .bind(since_ms)
    .fetch_all(&mut *connection)
    .await?;
    let jobs: Vec<(i64, String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT device_id, settings, scheduled_ms,
           (SELECT started_ms FROM runs WHERE job_id = jobs.id
              AND state IN ('succeeded', 'warnings') ORDER BY id DESC LIMIT 1)
         FROM jobs ORDER BY id",
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut devices: Vec<(i64, DeviceFigures)> = rows
        .into_iter()
        .map(|row| {
            let figures = DeviceFigures {
                name: row.name,
                good: row.good,
                gaps: row.gaps,
                failed: row.failed,
                newest_ms: row.newest_ms,
                overdue: Vec::new(),
                paused: row.paused,
            };
            (row.id, figures)
        })
        .collect();
    for (device, settings, scheduled_ms, good_ms) in jobs {
        let job: JobSettings = from_json(&settings)?;
        let limit = overdue_after_ms(&job.schedules, overdue_days).filter(|_| runs_by_itself(&job));
        let since = good_ms.unwrap_or(0).max(scheduled_ms);
        if limit.is_some_and(|limit| now_ms - since > limit) {
            let of = devices.iter_mut().find(|(id, _)| *id == device);
            if let Some((_, figures)) = of {
                figures.overdue.push(job.name);
            }
        }
    }
    let mut devices: Vec<DeviceFigures> = devices.into_iter().map(|(_, of)| of).collect();
    // What needs somebody comes first; the names stay in order.
    devices.sort_by_key(|of| (of.overdue.is_empty(), of.failed == 0, of.gaps == 0));

    let stored: Option<(i64, i64)> = sqlx::query_as(
        "SELECT measured_ms, stored_bytes FROM storage_samples WHERE measured_ms <= ?
         ORDER BY hour DESC LIMIT 1",
    )
    .bind(now_ms)
    .fetch_optional(&mut *connection)
    .await?;
    let before: Option<i64> = match stored {
        // One of much earlier is no growth of a week.
        Some((measured_ms, _)) => sqlx::query_scalar(
            "SELECT stored_bytes FROM storage_samples WHERE measured_ms <= ? AND measured_ms > ?
                 ORDER BY hour DESC LIMIT 1",
        )
        .bind(measured_ms - WEEK_MS)
        .bind(measured_ms - WEEK_MS - 2 * DAY_MS)
        .fetch_optional(&mut *connection)
        .await?,
        None => None,
    };
    let (checked_ms, damaged): (Option<i64>, bool) = sqlx::query_as(
        "SELECT json_extract(last, '$.finished_ms'), EXISTS (SELECT 1 FROM damaged_objects)
         FROM check_state",
    )
    .fetch_one(connection)
    .await?;
    let stored_bytes = stored.map(|(_, bytes)| bytes);
    Ok(Figures {
        offset_minutes,
        devices,
        stored_bytes,
        grown_bytes: stored_bytes.zip(before).map(|(now, before)| now - before),
        checked_ms,
        damaged,
        copy,
    })
}

impl Figures {
    /// The text in one language. Computers that do not fit into `max_bytes` are only counted.
    pub(super) fn written(&self, texts: &Texts, max_bytes: usize) -> String {
        let words = &texts.report;
        let sum = |of: fn(&DeviceFigures) -> i64| self.devices.iter().map(of).sum::<i64>();
        let mut text = format!(
            "{}\n{}",
            words.week,
            counts(texts, sum(|d| d.good), sum(|d| d.gaps), sum(|d| d.failed))
        );
        let end = self.of_store(texts);
        let mut left = self.devices.len();
        for device in &self.devices {
            let block = self.of_device(device, texts);
            if text.len() + block.len() + end.len() + MORE_ROOM > max_bytes {
                let _ = write!(text, "\n\n... +{left}");
                break;
            }
            text.push_str(&block);
            left -= 1;
        }
        text + &end
    }

    fn of_device(&self, device: &DeviceFigures, texts: &Texts) -> String {
        let words = &texts.report;
        let mut text = format!(
            "\n\n{}\n{}",
            device.name,
            counts(texts, device.good, device.gaps, device.failed)
        );
        let newest = device.newest_ms.map(|ms| self.at(ms));
        let newest = newest.as_deref().unwrap_or(words.never);
        let _ = write!(text, "\n{}: {newest}", words.newest);
        if !device.overdue.is_empty() {
            let _ = write!(text, "\n{}: {}", words.overdue, device.overdue.join(", "));
        }
        if device.paused {
            let _ = write!(text, "\n{}", words.paused);
        }
        text
    }

    fn of_store(&self, texts: &Texts) -> String {
        let words = &texts.report;
        let mut text = String::from("\n");
        if let Some(stored) = self.stored_bytes {
            let _ = write!(text, "\n{}: {}", words.stored, size(stored, words.comma));
            if let Some(grown) = self.grown_bytes {
                let sign = if grown < 0 { "-" } else { "+" };
                let grown = size(grown.saturating_abs(), words.comma);
                let _ = write!(text, " ({}: {sign}{grown})", words.grown);
            }
        }
        let checked = self.checked_ms.map(|ms| self.at(ms));
        let checked = checked.as_deref().unwrap_or(words.never);
        let _ = write!(text, "\n{}: {checked}", words.checked);
        if self.damaged {
            let _ = write!(
                text,
                "\n{}",
                texts.words(NoticeEvent::StoreDamaged, false).wrong
            );
        }
        let copy = match self.copy {
            CopyFigure::Off => words.off.to_owned(),
            CopyFigure::Unknown => return text,
            CopyFigure::Kept { complete_ms, .. } => complete_ms
                .map(|ms| self.at(ms))
                .unwrap_or_else(|| words.never.to_owned()),
        };
        let _ = write!(text, "\n{}: {copy}", words.copied);
        if matches!(self.copy, CopyFigure::Kept { failing: true, .. }) {
            let _ = write!(
                text,
                "\n{}",
                texts.words(NoticeEvent::CopyFailed, false).wrong
            );
        }
        text
    }

    /// By the clock of the admin, and the same in every language.
    fn at(&self, ms: i64) -> String {
        let local = Civil::of(ms + i64::from(self.offset_minutes) * MINUTE_MS);
        let (hour, minute, _) = local.time();
        let Civil {
            year, month, day, ..
        } = local;
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
    }
}

fn counts(texts: &Texts, good: i64, gaps: i64, failed: i64) -> String {
    let words = &texts.report;
    format!(
        "{}: {good}, {}: {gaps}, {}: {failed}",
        words.good, words.gaps, words.failed
    )
}

/// In the decimal units of the web interface, with one place behind the point.
fn size(bytes: i64, comma: bool) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    let (mut unit, mut divisor) = (0, 1000_i128);
    let tenths = |divisor: i128| (i128::from(bytes) * 10 + divisor / 2) / divisor;
    while tenths(divisor) >= 10_000 && unit + 1 < UNITS.len() {
        unit += 1;
        divisor *= 1000;
    }
    let tenths = tenths(divisor);
    let point = if comma { "," } else { "." };
    format!("{}{point}{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_time_is_by_the_clock_of_the_admin() {
        // Thursday, 24 December 2026, 12:00 UTC.
        let now = 1_798_113_600_000;
        assert_eq!(Civil::of(now).for_mail(), "Thu, 24 Dec 2026 12:00:00 +0000");
        let at = |weekday, hour, offset_minutes| {
            let weekly = WeeklyReport {
                weekday,
                hour,
                offset_minutes,
            };
            Civil::of(last_time(&weekly, now)).for_mail()
        };
        assert_eq!(at(1, 8, 60), "Mon, 21 Dec 2026 07:00:00 +0000");
        assert_eq!(at(4, 13, 60), "Thu, 24 Dec 2026 12:00:00 +0000");
        assert_eq!(at(4, 14, 60), "Thu, 17 Dec 2026 13:00:00 +0000");
        assert_eq!(at(5, 0, 14 * 60), "Thu, 24 Dec 2026 10:00:00 +0000");
        assert_eq!(at(7, 23, -14 * 60), "Mon, 21 Dec 2026 13:00:00 +0000");
    }

    #[test]
    fn sizes_have_one_place_and_the_point_of_the_language() {
        assert_eq!(size(0, false), "0.0 kB");
        assert_eq!(size(1_250_000_000, true), "1,3 GB");
        assert_eq!(size(999_990, false), "1.0 MB");
        assert_eq!(size(999_900, false), "999.9 kB");
        assert_eq!(size(i64::MAX, false), "9223.4 PB");
    }

    #[test]
    fn a_report_that_is_too_long_counts_the_rest() {
        let device = |index| DeviceFigures {
            name: format!("computer {index}"),
            ..DeviceFigures::default()
        };
        let figures = Figures {
            offset_minutes: 0,
            devices: (0..100).map(device).collect(),
            stored_bytes: Some(1),
            grown_bytes: None,
            checked_ms: None,
            damaged: false,
            copy: CopyFigure::Off,
        };
        for language in ["en", "ja", "ru"] {
            let texts = Texts::of(language).unwrap();
            let whole = figures.written(texts, usize::MAX);
            assert!(whole.contains("computer 99") && !whole.contains("... +"));
            let cut = figures.written(texts, 3900);
            assert!(cut.len() <= 3900 && cut.contains("... +"), "{language}");
            assert!(cut.contains(texts.report.copied));
        }
    }
}
