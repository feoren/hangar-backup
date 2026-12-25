//! The questions a measure and a check before deleting put to a device, and how fast the device
//! sent in its last backups.

use std::collections::HashSet;

use hangar_backup_protocol::agent::{CoverPage, Platform, FEATURE_MEASURE};
use hangar_backup_protocol::measure::{MeasureAnswer, MeasureRequest, MAX_MEASURE_GROUPS};
use hangar_backup_protocol::{validate_path, JobError};
use tokio::sync::mpsc;

use super::{is_path_of, Browsing, Commands, Question};
use crate::jobs::{require_access, JobsError};
use crate::names::parse;

/// As a job takes them.
const MAX_PATHS: usize = 200;
const MAX_PATTERNS: usize = 500;
const MAX_PATTERN_CHARS: usize = 1000;
const MAX_GROUP_ID: usize = 40;
/// Pages of a check that wait to be compared.
const PAGES_WAITING: usize = 2;
/// A backup that sent less, or was over sooner, says nothing about the speed of the line.
const MIN_SENT_BYTES: i64 = 100 * 1024 * 1024;
const MIN_SENDING_MS: i64 = 10_000;
/// Backups the speed is taken from.
const SPEED_RUNS: i64 = 5;

fn check(request: &MeasureRequest, platform: Platform) -> Result<(), JobsError> {
    let fits = |path: &String| validate_path(path).is_ok() && is_path_of(platform, path);
    if !(1..=MAX_PATHS).contains(&request.paths.len()) || !request.paths.iter().all(fits) {
        return Err(JobsError::Paths);
    }
    let patterns_fit = |patterns: &[String]| {
        patterns.len() <= MAX_PATTERNS
            && patterns
                .iter()
                .all(|text| (1..=MAX_PATTERN_CHARS).contains(&text.chars().count()))
    };
    let mut ids = HashSet::new();
    let group_fits = |id: &str| {
        (1..=MAX_GROUP_ID).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    };
    if !patterns_fit(&request.excludes)
        || request.groups.len() > MAX_MEASURE_GROUPS
        || !request.groups.iter().all(|group| {
            group_fits(&group.id) && ids.insert(&group.id) && patterns_fit(&group.patterns)
        })
    {
        return Err(JobsError::Settings(JobError::Excludes));
    }
    Ok(())
}

/// The numbers are the device's: only for the groups that were asked about, and none that neither
/// the database nor a browser keeps exact.
pub(super) fn sound(request: &MeasureRequest, mut answer: MeasureAnswer) -> Option<MeasureAnswer> {
    let asked = request.groups.iter().map(|group| &group.id);
    if !asked.eq(answer.groups.iter().map(|group| &group.id)) {
        return None;
    }
    let limited = |number: &mut u64| *number = (*number).min(1 << 53);
    limited(&mut answer.files);
    limited(&mut answer.bytes);
    limited(&mut answer.unreadable);
    for group in &mut answer.groups {
        limited(&mut group.files);
        limited(&mut group.bytes);
    }
    answer.bytes_per_second = None;
    Some(answer)
}

impl Commands {
    async fn platform_to_measure(&self, device: i64) -> Result<Platform, JobsError> {
        let mut connection = self.pool.acquire().await?;
        require_access(&mut connection, device).await?;
        let platform: Option<String> =
            sqlx::query_scalar("SELECT platform FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *connection)
                .await?;
        drop(connection);
        let platform = parse(&platform.ok_or(JobsError::Unknown)?)?;
        self.require_feature(device, FEATURE_MEASURE).await?;
        Ok(platform)
    }

    /// Asks a device what a job would take, as [`Commands::order_browse`].
    pub async fn order_measure(
        &self,
        device: i64,
        request: MeasureRequest,
        now_ms: i64,
    ) -> Result<Browsing<'_>, JobsError> {
        let platform = self.platform_to_measure(device).await?;
        check(&request, platform)?;
        Ok(self.ask(device, Question::Measure(Box::new(request)), now_ms))
    }

    /// Asks a device for everything in `path`; the pages come through the receiver before the
    /// answer. `path` comes back as the device will name it.
    pub async fn order_cover(
        &self,
        device: i64,
        mut path: String,
        now_ms: i64,
    ) -> Result<(Browsing<'_>, mpsc::Receiver<CoverPage>, String), JobsError> {
        let platform = self.platform_to_measure(device).await?;
        if validate_path(&path).is_err() || !is_path_of(platform, &path) {
            return Err(JobsError::Paths);
        }
        // The agent writes drives in upper case, and no path ends in a slash but a root.
        if path.as_bytes().get(1) == Some(&b':') {
            path[..1].make_ascii_uppercase();
        }
        while path.len() > 1 && path.ends_with('/') && !path.ends_with(":/") {
            path.pop();
        }
        let (pages, received) = mpsc::channel(PAGES_WAITING);
        let question = Question::Cover {
            path: path.clone(),
            pages,
        };
        Ok((self.ask(device, question, now_ms), received, path))
    }

    /// Where the pages of a check go; `None` when nobody waits for them.
    pub fn listing(&self, device: i64, command: i64) -> Option<mpsc::Sender<CoverPage>> {
        match self.browses().open.get(&command) {
            Some(open) if open.device == device => match &open.question {
                Question::Cover { pages, .. } => Some(pages.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Plain bytes a second the device sent in its last backups that sent enough to say.
    pub async fn speed(&self, device: i64) -> Result<Option<u64>, JobsError> {
        let (bytes, millis): (Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT SUM(sent), SUM(took) FROM
               (SELECT CAST(json_extract(stats, '$.bytes_uploaded') AS INTEGER) AS sent,
                       finished_ms - started_ms AS took
                FROM runs
                WHERE device_id = ?1 AND state IN ('succeeded', 'warnings')
                  AND CAST(json_extract(stats, '$.bytes_uploaded') AS INTEGER) >= ?2
                  AND finished_ms - started_ms >= ?3
                ORDER BY id DESC LIMIT ?4)",
        )
        .bind(device)
        .bind(MIN_SENT_BYTES)
        .bind(MIN_SENDING_MS)
        .bind(SPEED_RUNS)
        .fetch_one(&self.pool)
        .await?;
        Ok(bytes
            .zip(millis)
            .map(|(bytes, millis)| (bytes / (millis / 1000).max(1)).unsigned_abs()))
    }
}
