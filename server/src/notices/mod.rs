//! Notices to the admin (ADR 0006). Every round looks at what is wrong now and compares it with
//! what was wrong before; a difference goes into the outbox together with the new state, so the
//! same trouble is told once and its end once, also across a restart. The outbox is sent from
//! afterwards and keeps what a channel did not take.
//!
//! Notices name computers and jobs, never a path. The settings with their secrets rest sealed.

mod former;
mod look;
mod mail;
mod send;
mod settings;
mod texts;
mod weekly;

use std::collections::HashSet;

use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::{NoticeEvent, NoticeSettings, NoticeTest};
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use zeroize::Zeroizing;

use crate::activity;
use crate::clock::now_ms;
use crate::outgoing::Outgoing;
use crate::person::Person;
use crate::store::{Seal, SealError, Store};
use look::Notice;
use send::send;
use settings::shown;
pub use weekly::CopyFigure;

const PURPOSE: &str = "notices";
const SETTINGS_KEY: &str = "notices";
const MAX_SETTINGS_BYTES: usize = 256 * 1024;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const DEFAULT_OVERDUE_DAYS: u32 = 5;
/// All that can be chosen: the weekly report has a setting of its own, and the last word to a channel
/// is always sent.
const EVENTS: [NoticeEvent; 14] = [
    NoticeEvent::BackupFailed,
    NoticeEvent::BackupGaps,
    NoticeEvent::BackupOverdue,
    NoticeEvent::MassChange,
    NoticeEvent::StoreDamaged,
    NoticeEvent::CopyFailed,
    NoticeEvent::DiskLow,
    NoticeEvent::TrialFailed,
    NoticeEvent::QuotaNear,
    NoticeEvent::LockLowering,
    NoticeEvent::LockRaised,
    NoticeEvent::ClockJumped,
    NoticeEvent::RescueCode,
    NoticeEvent::RescueUsed,
];
/// Those that settings from before them cannot name. They are on until somebody saves the settings
/// without them, which the key in `meta` tells.
const NEWER: [(&str, &[NoticeEvent]); 2] = [
    (
        "notices_know_lock",
        &[
            NoticeEvent::LockLowering,
            NoticeEvent::LockRaised,
            NoticeEvent::ClockJumped,
        ],
    ),
    (
        "notices_know_rescue",
        &[NoticeEvent::RescueCode, NoticeEvent::RescueUsed],
    ),
];

#[derive(Debug, thiserror::Error)]
pub enum NoticeError {
    /// Only what is wrong, never the value.
    #[error("the settings of the notices are not valid: {0}")]
    Settings(&'static str),
    #[error("the settings of the notices cannot be read")]
    Unreadable,
    /// Nothing was saved.
    #[error("too many channels of before still wait for their last notice; try again later")]
    FormerChannels,
    #[error("encrypting the settings of the notices: {0}")]
    Seal(#[from] SealError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

/// The disk of the store.
#[derive(Debug, Clone, Copy)]
pub struct Disk {
    pub free: u64,
    pub total: u64,
}

/// The events have no order.
fn is_same(one: &NoticeSettings, other: &NoticeSettings) -> bool {
    let events =
        |settings: &NoticeSettings| -> HashSet<_> { settings.events.iter().copied().collect() };
    let rest = |settings: &NoticeSettings| NoticeSettings {
        events: Vec::new(),
        ..settings.clone()
    };
    events(one) == events(other) && rest(one) == rest(other)
}

pub struct Notices {
    pool: SqlitePool,
    seal: Seal,
    mac_key: Zeroizing<[u8; 32]>,
    /// One trial at a time.
    trials: Semaphore,
}

impl Notices {
    pub fn of(store: &Store) -> Self {
        Self {
            pool: store.pool(),
            seal: store.seal(PURPOSE),
            mac_key: store.mac_key(PURPOSE),
            trials: Semaphore::new(1),
        }
    }

    /// With every secret, for the server itself.
    async fn stored(&self) -> Result<NoticeSettings, NoticeError> {
        let mut connection = self.pool.acquire().await?;
        self.stored_in(&mut connection).await
    }

    async fn stored_in(
        &self,
        connection: &mut SqliteConnection,
    ) -> Result<NoticeSettings, NoticeError> {
        let sealed: Option<Vec<u8>> = sqlx::query_scalar("SELECT value FROM meta WHERE key = ?")
            .bind(SETTINGS_KEY)
            .fetch_optional(&mut *connection)
            .await?;
        let Some(sealed) = sealed else {
            return Ok(NoticeSettings {
                channels: Vec::new(),
                events: EVENTS.to_vec(),
                overdue_days: DEFAULT_OVERDUE_DAYS,
                language: "en".to_owned(),
                weekly: None,
            });
        };
        let mut settings: NoticeSettings = self
            .seal
            .open(PURPOSE.as_bytes(), &sealed, MAX_SETTINGS_BYTES)
            .map(Zeroizing::new)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .ok_or(NoticeError::Unreadable)?;
        for (key, newer) in NEWER {
            let knows: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM meta WHERE key = ?)")
                    .bind(key)
                    .fetch_one(&mut *connection)
                    .await?;
            if !knows {
                settings.events.extend(newer);
            }
        }
        Ok(settings)
    }

    /// For the web interface: no secret, no address that holds one.
    pub async fn settings(&self) -> Result<NoticeSettings, NoticeError> {
        let mut settings = self.stored().await?;
        for channel in &mut settings.channels {
            *channel = shown(channel);
        }
        Ok(settings)
    }

    /// Also puts the last word to the channels of before into the outbox, see [`former`].
    pub async fn save(&self, settings: NoticeSettings) -> Result<(), NoticeError> {
        let settings = self.completed(settings).await?;
        let plain = serde_json::to_vec(&settings).map(Zeroizing::new);
        let plain = plain.map_err(|_| NoticeError::Unreadable)?;
        let sealed = self.seal.seal(PURPOSE.as_bytes(), &plain)?;
        let now_ms = now_ms();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let before = self.stored_in(&mut tx).await?;
        self.take_leave(&mut tx, &before, &settings, now_ms).await?;
        if !is_same(&before, &settings) {
            let deed = Deed::NoticesChanged;
            activity::note(&mut tx, Person::Admin, deed, None, None, now_ms).await?;
        }
        sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
            .bind(SETTINGS_KEY)
            .bind(sealed)
            .execute(&mut *tx)
            .await?;
        for (key, _) in NEWER {
            sqlx::query("INSERT OR IGNORE INTO meta (key, value) VALUES (?, x'01')")
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
        if settings.weekly != before.weekly {
            weekly::plan(&mut tx, now_ms).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Sends a trial through every channel and saves nothing.
    pub async fn test(
        &self,
        out: &Outgoing,
        settings: NoticeSettings,
        now_ms: i64,
    ) -> Result<NoticeTest, NoticeError> {
        let settings = self.completed(settings).await?;
        let notice = Notice {
            event: NoticeEvent::BackupFailed,
            over: false,
            device: None,
            job: None,
            at_ms: now_ms,
            days: None,
            trial: true,
            milder: false,
            paused: false,
            report: None,
        };
        Ok(self.try_out(out, settings, notice, now_ms).await)
    }

    /// Sends one notice through every channel right away and tells what came of it.
    async fn try_out(
        &self,
        out: &Outgoing,
        settings: NoticeSettings,
        notice: Notice,
        now_ms: i64,
    ) -> NoticeTest {
        let _one = self.trials.acquire().await;
        let mut sending = JoinSet::new();
        for (index, channel) in settings.channels.iter().cloned().enumerate() {
            let (out, notice, settings) = (out.clone(), notice.clone(), settings.clone());
            sending.spawn(async move {
                let sent = send(&out, &channel, &settings, &notice, now_ms).await;
                let error = match sent {
                    Ok(refused) if refused.is_empty() => None,
                    Ok(refused) => {
                        let refused = refused.iter().map(ToString::to_string);
                        Some(refused.collect::<Vec<_>>().join("; "))
                    }
                    Err(error) => Some(error.to_string()),
                };
                (index, error)
            });
        }
        let mut errors = vec![Some("not sent".to_owned()); settings.channels.len()];
        while let Some(done) = sending.join_next().await {
            if let Ok((index, error)) = done {
                errors[index] = error;
            }
        }
        NoticeTest { errors }
    }
}
