//! The last word to the channels of before. Whoever takes over a session of the admin could otherwise
//! make the server silent first and do afterwards what the notices tell of.
//!
//! A channel that was taken out or changed is kept, sealed, with the notices that still go to it and
//! goes with the last of them.

use hangar_backup_protocol::watch::{NoticeChannel, NoticeEvent, NoticeSettings};
use sqlx::SqliteConnection;
use zeroize::Zeroizing;

use super::look::untold_sticks;
use super::news::{self, News};
use super::{NoticeError, Notices, MAX_SETTINGS_BYTES};
use crate::names::name;

/// Another context than that of the settings, so neither can be put in the place of the other.
const CONTEXT: &[u8] = b"notices/former";
/// So many channels of before are kept at most. Beyond that the settings cannot be changed in a way
/// that adds one: dropping one instead would be a way to make the server silent.
const MAX_FORMER: i64 = 20;
/// What nobody turns off without a word.
pub(super) const GUARDED: [NoticeEvent; 14] = [
    NoticeEvent::LockRaised,
    NoticeEvent::LockLowering,
    NoticeEvent::RescueCode,
    NoticeEvent::RescueUsed,
    NoticeEvent::PasswordKnown,
    NoticeEvent::MemberAdded,
    NoticeEvent::BackupsDeleted,
    NoticeEvent::CopyWeakened,
    NoticeEvent::BackupsWeakened,
    NoticeEvent::MemberAccess,
    NoticeEvent::DeviceAdded,
    NoticeEvent::TrialsOff,
    NoticeEvent::PasskeyAdded,
    NoticeEvent::ShareCreated,
];

impl Notices {
    /// Part of the transaction that saves `new` in the place of `old`.
    pub(super) async fn take_leave(
        &self,
        tx: &mut SqliteConnection,
        old: &NoticeSettings,
        new: &NoticeSettings,
        now_ms: i64,
    ) -> Result<(), NoticeError> {
        let is_off =
            |event: &NoticeEvent| old.events.contains(event) && !new.events.contains(event);
        let silenced = GUARDED.iter().any(is_off);
        // Not looked at yet, and afterwards nobody would tell these channels.
        let (raised, lowering): (bool, bool) = sqlx::query_as(
            "SELECT raise_told = 0, lowering_from_ms IS NOT NULL AND lowering_told = 0 FROM lock_state",
        )
        .fetch_one(&mut *tx)
        .await?;
        let mut untold = Vec::new();
        for (event, waits) in [
            (NoticeEvent::LockRaised, raised),
            (NoticeEvent::LockLowering, lowering),
        ] {
            if waits {
                untold.push(News::new(event));
            }
        }
        for (event, _, device) in untold_sticks(&mut *tx).await? {
            untold.push(News {
                device: Some(device),
                ..News::new(event)
            });
        }
        untold.extend(news::untold(&mut *tx).await?);
        let mut leaves = false;
        for channel in &old.channels {
            let stays = new.channels.contains(channel);
            if stays && !silenced {
                continue;
            }
            let id = self.channel_id(channel);
            leaves |= !stays;
            let former = match stays {
                true => None,
                false => Some(self.sealed_former(channel, &old.language)?),
            };
            if let Some(former) = &former {
                let same_place = |new: &NoticeChannel| self.channel_id(new) == id;
                let other_key = new.channels.iter().any(same_place);
                keep_waiting(&mut *tx, &id, former, other_key).await?;
            }
            let former = former.as_deref();
            for news in &untold {
                if old.events.contains(&news.event) && (!stays || is_off(&news.event)) {
                    put(&mut *tx, &id, news, former, now_ms).await?;
                }
            }
            let last = News::new(NoticeEvent::NoticesChanged);
            put(&mut *tx, &id, &last, former, now_ms).await?;
        }
        if leaves {
            let kept: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT former) FROM notice_outbox")
                .fetch_one(tx)
                .await?;
            if kept > MAX_FORMER {
                return Err(NoticeError::FormerChannels);
            }
        }
        Ok(())
    }

    fn sealed_former(
        &self,
        channel: &NoticeChannel,
        language: &str,
    ) -> Result<Vec<u8>, NoticeError> {
        let former = (channel, language);
        let plain = serde_json::to_vec(&former).map(Zeroizing::new);
        let plain = plain.map_err(|_| NoticeError::Unreadable)?;
        Ok(self.seal.seal(CONTEXT, &plain)?)
    }

    /// The channel and its language, `None` when it cannot be read.
    pub(super) fn opened_former(&self, sealed: &[u8]) -> Option<(NoticeChannel, String)> {
        let plain = self.seal.open(CONTEXT, sealed, MAX_SETTINGS_BYTES);
        serde_json::from_slice(&plain.map(Zeroizing::new)?).ok()
    }
}

/// What waits for a channel that goes and is one of [`GUARDED`] still goes there. With another key
/// for the same place it waits for both, as nobody knows which of the two works.
async fn keep_waiting(
    tx: &mut SqliteConnection,
    channel: &[u8],
    former: &[u8],
    other_key: bool,
) -> Result<(), sqlx::Error> {
    let keep = match other_key {
        true => {
            "INSERT INTO notice_outbox
               (channel, event, over, device_name, job_name, member_name, created_ms, next_ms,
                tries, former)
             SELECT channel, event, over, device_name, job_name, member_name, created_ms, next_ms,
                tries, ?2
             FROM notice_outbox
             WHERE channel = ?1 AND former IS NULL
               AND event IN ('lock_raised', 'lock_lowering', 'rescue_code', 'rescue_used',
                             'password_known', 'member_added', 'backups_deleted', 'copy_weakened',
                             'backups_weakened', 'member_access', 'device_added',
                             'trials_off', 'passkey_added', 'share_created',
                             'notices_changed')
             ORDER BY id"
        }
        false => {
            "UPDATE notice_outbox SET former = ?2
             WHERE channel = ?1 AND former IS NULL
               AND event IN ('lock_raised', 'lock_lowering', 'rescue_code', 'rescue_used',
                             'password_known', 'member_added', 'backups_deleted', 'copy_weakened',
                             'backups_weakened', 'member_access', 'device_added',
                             'trials_off', 'passkey_added', 'share_created',
                             'notices_changed')"
        }
    };
    sqlx::query(keep)
        .bind(channel)
        .bind(former)
        .execute(tx)
        .await?;
    Ok(())
}

pub(super) async fn put(
    tx: &mut SqliteConnection,
    channel: &[u8],
    news: &News,
    former: Option<&[u8]>,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notice_outbox
           (channel, event, over, device_name, job_name, member_name, created_ms, next_ms, former)
         VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?6, ?7)",
    )
    .bind(channel)
    .bind(name(news.event)?)
    .bind(&news.device)
    .bind(&news.job)
    .bind(&news.member)
    .bind(now_ms)
    .bind(former)
    .execute(tx)
    .await?;
    Ok(())
}
