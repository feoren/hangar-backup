//! What somebody did that the admin is told of, read from the list of what happened: whoever does it
//! writes its entry in the same transaction, so none is missed. Each is told once and has no end.

use hangar_backup_protocol::people::{Deed, ADMIN_NAME};
use hangar_backup_protocol::watch::NoticeEvent;
use sqlx::SqliteConnection;

use crate::names::parse;
use crate::wrong_codes::FREE;

/// The event and whom or what it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct News {
    pub(super) event: NoticeEvent,
    pub(super) device: Option<String>,
    pub(super) job: Option<String>,
    pub(super) member: Option<String>,
}

impl News {
    pub(super) fn new(event: NoticeEvent) -> Self {
        Self {
            event,
            device: None,
            job: None,
            member: None,
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    deed: String,
    member: Option<String>,
    about: Option<String>,
}

/// What nobody was told of, oldest first. The same several times in a round is said once.
pub(super) async fn untold(tx: &mut SqliteConnection) -> Result<Vec<News>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT deed, member, about FROM activity
         WHERE id > (SELECT last FROM activity_told)
           AND (deed IN ('member_added', 'member_invited', 'backups_deleted', 'job_deleted',
                         'device_deleted', 'copy_weakened', 'retention_shortened', 'job_narrowed',
                         'job_off', 'device_detached', 'member_unlocked',
                         'device_added', 'trials_off', 'passkey_added',
                         'share_created')
                -- Of a member. Whoever turns off their own needs the code for it.
                OR (deed = 'second_factor_off' AND about IS NOT NULL)
                OR (deed = 'code_missing' AND count >= ?))
         ORDER BY id",
    )
    .bind(FREE)
    .fetch_all(tx)
    .await?;
    let mut untold: Vec<News> = Vec::new();
    for Row {
        deed,
        member,
        about,
    } in rows
    {
        let news = match parse(&deed)? {
            Deed::MemberAdded | Deed::MemberInvited => News {
                member: about,
                ..News::new(NoticeEvent::MemberAdded)
            },
            Deed::JobDeleted => News {
                job: about,
                ..News::new(NoticeEvent::BackupsDeleted)
            },
            Deed::MemberUnlocked | Deed::SecondFactorOff => News {
                member: about,
                ..News::new(NoticeEvent::MemberAccess)
            },
            Deed::RetentionShortened | Deed::JobNarrowed | Deed::JobOff => News {
                job: about,
                ..News::new(NoticeEvent::BackupsWeakened)
            },
            Deed::DeviceDetached => News {
                device: about,
                ..News::new(NoticeEvent::BackupsWeakened)
            },
            Deed::DeviceAdded => News {
                device: about,
                ..News::new(NoticeEvent::DeviceAdded)
            },
            // Never what the link is for.
            Deed::ShareCreated => News {
                device: about,
                ..News::new(NoticeEvent::ShareCreated)
            },
            Deed::TrialsOff => News::new(NoticeEvent::TrialsOff),
            Deed::CopyWeakened => News::new(NoticeEvent::CopyWeakened),
            Deed::CodeMissing => News {
                member: Some(member.unwrap_or_else(|| ADMIN_NAME.to_owned())),
                ..News::new(NoticeEvent::PasswordKnown)
            },
            Deed::PasskeyAdded => News {
                member: Some(member.unwrap_or_else(|| ADMIN_NAME.to_owned())),
                ..News::new(NoticeEvent::PasskeyAdded)
            },
            _ => News {
                device: about,
                ..News::new(NoticeEvent::BackupsDeleted)
            },
        };
        if !untold.contains(&news) {
            untold.push(news);
        }
    }
    Ok(untold)
}

/// Everything up to now, also when nobody wanted to hear of it.
pub(super) async fn is_told(tx: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE activity_told SET last = MAX(last, (SELECT COALESCE(MAX(id), 0) FROM activity))",
    )
    .execute(tx)
    .await?;
    Ok(())
}
