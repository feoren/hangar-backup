//! Types of the web interface for several users and the lock period (ADR 0007), below `/api/v1`.

use serde::{Deserialize, Serialize};

/// Who is signed in. There is exactly one admin; everybody else is a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    /// Sees, restores and downloads from the devices given to them, and restores each backup
    /// only onto the device it is from. Everything else answers 403 `admin_only`, and what is not theirs 404, as if it were not there.
    Member,
}

/// `POST /login`. As with `LoginRequest`, 401 `code_needed` asks for the code.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInRequest {
    /// Of a member, in any case of letters; missing, empty or `admin` is the admin. An unknown
    /// name cannot be told from a wrong password, neither by the answer nor by how long it takes.
    #[serde(default)]
    pub name: Option<String>,
    pub password: String,
    #[serde(default)]
    pub code: Option<String>,
}

/// Characters of a member's name after trimming, at least one and none that is invisible.
pub const MAX_MEMBER_NAME_CHARS: usize = 40;
pub const MAX_MEMBERS: usize = 100;

/// Nobody else may have it, in any case of letters.
pub const ADMIN_NAME: &str = "admin";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberState {
    /// Has no password: the invite was not used yet, or it ran out.
    Invited,
    Active,
    /// Cannot sign in until the admin unlocks them.
    Locked,
}

/// One of the answer to `GET /members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub id: i64,
    pub name: String,
    pub state: MemberState,
    /// The devices given to them.
    pub devices: Vec<i64>,
    pub second_factor: bool,
    pub last_seen_at: Option<i64>,
    /// While an invite is open.
    pub invited_until: Option<i64>,
}

/// `POST /members`, answer [`MemberInvite`], and `PUT /members/{id}`. With `password` and `code`
/// beside the fields, see `docs/http-api.md`: always for a new member, and for more devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberSettings {
    pub name: String,
    pub devices: Vec<i64>,
}

/// How long the code of an invite works, once.
pub const MEMBER_INVITE_HOURS: i64 = 24;

/// Answer to `POST /members` and `POST /members/{id}/invite`, this one time. No `Debug`, which
/// would show the code. The interface makes `/#join=<code>` of it: what follows the `#` is sent to
/// no server and stands in no log.
#[derive(Clone, Serialize, Deserialize)]
pub struct MemberInvite {
    pub member_id: i64,
    pub code: String,
    pub expires_at: i64,
}

/// `PUT /members/{id}/locked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberLock {
    pub locked: bool,
}

/// `POST /join`, without a session: sets the password of the member the code was made for and
/// signs them in.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinRequest {
    pub code: String,
    pub password: String,
}

/// What somebody did. Never names a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deed {
    SignedIn,
    /// Somebody tried with this name, or as the admin, and failed; at most one an hour is noted.
    SignInFailed,
    PasswordChanged,
    SecondFactorOn,
    SecondFactorOff,
    /// Files or a folder of a backup were downloaded or shown; one an hour for each device.
    Downloaded,
    Restored,
    MemberAdded,
    /// The name or the devices.
    MemberChanged,
    MemberInvited,
    MemberLocked,
    MemberUnlocked,
    MemberRemoved,
    BackupsDeleted,
    JobDeleted,
    DeviceDeleted,
    DeviceDetached,
    LockRaised,
    /// Asked for, not yet in force.
    LockLowering,
    LockLoweringWithdrawn,
    /// The settings of the notices.
    NoticesChanged,
    /// A rescue code for the images of a device was made.
    RescueCode,
    /// A boot stick used the code; the entry has its address.
    RescueSession,
    /// It began to read an image.
    RescueRead,
    RescueRestored,
    RescueFailed,
    /// The code and the access of the stick were taken back.
    RescueEnded,
    /// Somebody showed the right password and no right code of the second factor after it; the count
    /// says how many wrong ones. One entry a day from the fifth on.
    CodeMissing,
    /// The second copy got a place or other keys for it, or keeps what was deleted for longer.
    CopyChanged,
    /// It got another place or none, or keeps what was deleted for fewer days.
    CopyWeakened,
    /// A job keeps fewer backups than before.
    RetentionShortened,
    /// A job lost a folder, its schedule or a program that runs with it, got one more pattern to leave
    /// out, runs much more rarely, or has another program or reads another image file.
    JobNarrowed,
    JobOff,
    /// By the admin, not at the device.
    DevicePaused,
    /// The limit of a device.
    QuotaSet,
    CheckChanged,
    AlarmDismissed,
    /// An emergency drill was finished: every step done, or passed over because there is none.
    DrillDone,
    /// A backup that was kept may be deleted by the retention again.
    BackupReleased,
    /// An invite for a new device was made.
    DeviceInvited,
    /// A new device used it. Noted for the admin, whose invite it was.
    DeviceAdded,
    /// No trial is made by itself any more.
    TrialsOff,
    /// They are made after another number of days, or are on again.
    TrialsChanged,
    /// The retention, held after the database was completed, deletes old backups again.
    RetentionResumed,
    /// A link to a file or folder of a backup of the device was made.
    ShareCreated,
    /// It was taken back before its time.
    ShareEnded,
    /// Somebody downloaded the file through it; one an hour for each link.
    ShareUsed,
    /// Somebody made a passkey for themselves, which signs in without the password.
    PasskeyAdded,
    PasskeyRemoved,
    /// A backup of the device, or a folder of it, was downloaded as an encrypted file.
    Exported,
}

/// Who did something. A boot stick is nobody who is signed in: whoever holds it may be somebody
/// else than the admin who made its code. The same goes for a guest, who has a link to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Admin,
    Member,
    Stick,
    Guest,
}

impl From<Role> for Actor {
    fn from(role: Role) -> Self {
        match role {
            Role::Admin => Self::Admin,
            Role::Member => Self::Member,
        }
    }
}

/// One of the answer to `GET /activity?before=&limit=`, newest first; kept for [`ACTIVITY_DAYS`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub id: i64,
    pub at: i64,
    pub role: Actor,
    /// Of the member as it was then, also when they are gone; `None` for the admin, a stick and a guest, and
    /// with [`Actor::Member`] for a sign-in with a name nobody has.
    pub member: Option<String>,
    pub deed: Deed,
    /// The device, job or member it was done to, as it was called then.
    pub about: Option<String>,
    /// How many, for deleted backups; how often within an hour, for what a member did more than once.
    pub count: Option<u64>,
    /// Where a boot stick used its code from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

pub const ACTIVITY_DAYS: i64 = 180;

/// 1 to this many days.
pub const MAX_LOCK_DAYS: u16 = 365;

/// `PUT /lock`. No backup is deleted before it is so many days old, by nobody and nothing.
/// A longer period than the one in force needs the password, and the code when the second factor is
/// on: it cannot be taken back before its time. Without `Debug`, for the password.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockRequest {
    /// `None` turns it off.
    pub days: Option<u16>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

/// Answer to `GET /lock` and `PUT /lock`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockStatus {
    /// In force now.
    pub days: Option<u16>,
    pub lowering: Option<LockLowering>,
    /// Backups that nobody can delete at the moment.
    pub locked: u64,
}

/// A shorter period, or none, waits until the present one has passed since it was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockLowering {
    pub days: Option<u16>,
    pub from: i64,
}
