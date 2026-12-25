//! Whether there is a newer version of this server. Off until the admin turns it on; then the server
//! asks the page of its releases once a day. It never updates itself (ADR 0009).
//!
//! The question names nothing of this server, not even its version, and of the answer only the number
//! of the version is read. None of its texts is shown or logged.

use std::time::Duration;

use hangar_backup_protocol::upkeep::ServerUpdate;
use hyper::body::Bytes;
use hyper::header::{ACCEPT, USER_AGENT};
use hyper::Request;
use serde::Deserialize;
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::Notify;

use crate::agents::is_newer;
use crate::outgoing::{Address, Outgoing, OutgoingError};
use crate::VERSION;

/// Its newest release that is neither a draft nor a trial version.
const RELEASES: &str = "https://api.github.com/repos/feoren/hangar-backup/releases/latest";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum LookError {
    #[error("the releases of the server cannot be asked for: {0}")]
    Outgoing(#[from] OutgoingError),
    #[error("the page of the releases does not name a version")]
    Answer,
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

pub struct ServerUpdates {
    pool: SqlitePool,
    /// Another one in tests, which never ask the real one.
    pub releases: String,
    /// Told when the admin turns it on.
    pub(crate) turned_on: Notify,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

impl ServerUpdates {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            releases: RELEASES.to_owned(),
            turned_on: Notify::new(),
        }
    }

    pub async fn status(&self) -> Result<ServerUpdate, sqlx::Error> {
        let (looks, checked_ms, failed, version): (bool, Option<i64>, bool, Option<String>) =
            sqlx::query_as("SELECT looks, checked_ms, failed, version FROM server_update")
                .fetch_one(&self.pool)
                .await?;
        Ok(ServerUpdate {
            looks,
            checked_at: checked_ms.map(|ms| ms / 1000),
            failed,
            newer: version.filter(|version| looks && is_newer(version, VERSION)),
        })
    }

    pub async fn save(&self, looks: bool) -> Result<(), sqlx::Error> {
        let changed = sqlx::query("UPDATE server_update SET looks = ?1 WHERE looks <> ?1")
            .bind(looks)
            .execute(&self.pool)
            .await?;
        if looks && changed.rows_affected() > 0 {
            self.turned_on.notify_one();
        }
        Ok(())
    }

    /// Asks when that is due: once a day, however often it fails, is turned off and on again or the
    /// server starts anew.
    pub async fn look(&self, out: &Outgoing, now_ms: i64) -> Result<(), LookError> {
        // Noted before the question goes out. One from the future is of a clock that was wrong.
        let due = sqlx::query(
            "UPDATE server_update SET checked_ms = ?1
             WHERE looks = 1 AND (checked_ms IS NULL OR checked_ms <= ?1 - ?2 OR checked_ms > ?1)",
        )
        .bind(now_ms)
        .bind(DAY_MS)
        .execute(&self.pool)
        .await?;
        if due.rows_affected() == 0 {
            return Ok(());
        }
        let found = self.ask(out).await;
        // What was found before stays when nobody answers.
        sqlx::query("UPDATE server_update SET failed = ?, version = COALESCE(?, version)")
            .bind(found.is_err())
            .bind(found.as_ref().ok())
            .execute(&self.pool)
            .await?;
        found.map(drop)
    }

    async fn ask(&self, out: &Outgoing) -> Result<String, LookError> {
        let address = Address::parse(&self.releases).ok_or(LookError::Answer)?;
        let request = Request::get(address.path.as_str())
            // GitHub refuses a request without one. Everybody who asks sends the same.
            .header(USER_AGENT, "hangar-backup")
            .header(ACCEPT, "application/vnd.github+json")
            .body(Bytes::new())
            .map_err(|_| LookError::Answer)?;
        let mut site = out.site(address);
        let answer = site.send(request, MAX_ANSWER_BYTES, LIMIT).await?;
        let answer = answer.accepted()?;
        // The error of the reader may quote the answer, so it is not kept.
        let release: Release =
            serde_json::from_slice(&answer.body).map_err(|_| LookError::Answer)?;
        if release.draft || release.prerelease {
            return Err(LookError::Answer);
        }
        version_of(&release.tag_name).ok_or(LookError::Answer)
    }
}

/// `1.2.3` or `1.2.3-456` of a tag such as `v1.2.3`, written anew from its numbers.
fn version_of(tag: &str) -> Option<String> {
    let number = |text: &str| -> Option<u32> {
        let ok = (1..=9).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit());
        text.parse().ok().filter(|_| ok)
    };
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let (version, build) = match version.split_once('-') {
        Some((version, build)) => (version, Some(number(build)?)),
        None => (version, None),
    };
    let numbers: Vec<u32> = version.split('.').map(number).collect::<Option<_>>()?;
    let [major, minor, patch] = numbers[..] else {
        return None;
    };
    let version = format!("{major}.{minor}.{patch}");
    Some(match build {
        Some(build) => format!("{version}-{build}"),
        None => version,
    })
}

/// What the notices say of it.
pub(crate) enum Newer {
    None,
    Untold,
    Told,
}

pub(crate) async fn newer(connection: &mut SqliteConnection) -> Result<Newer, sqlx::Error> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT version, told FROM server_update WHERE looks = 1 AND version IS NOT NULL",
    )
    .fetch_optional(connection)
    .await?;
    Ok(match row {
        Some((version, _)) if !is_newer(&version, VERSION) => Newer::None,
        Some((version, told)) if told.as_deref() == Some(&version) => Newer::Told,
        Some(_) => Newer::Untold,
        None => Newer::None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_version_is_read_from_a_tag() {
        for (tag, version) in [
            ("v0.4.0", Some("0.4.0")),
            ("0.4.0", Some("0.4.0")),
            ("v0.4.0-1126", Some("0.4.0-1126")),
            ("v00.4.0", Some("0.4.0")),
            ("vv0.4.0", None),
            ("v0.4", None),
            ("v0.4.0.1", None),
            ("v0.4.0-rc1", None),
            ("v0.4.0-", None),
            ("v0.4.0-1-2", None),
            ("v0.4.+1", None),
            ("v0.4.0 ", None),
            ("v0.4.1234567890", None),
            ("<b>9.9.9</b>", None),
            ("", None),
        ] {
            assert_eq!(version_of(tag).as_deref(), version, "{tag}");
        }
    }
}
