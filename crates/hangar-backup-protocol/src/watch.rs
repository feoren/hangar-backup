//! What the server does by itself to keep the backups safe, and how the admin sets it (ADR 0006):
//! notices, the check of the store, the second copy, alarms, kept backups and the second factor.
//! `web/src/api.ts` mirrors these types. Times are seconds since 1970 (UTC).

use serde::{Deserialize, Serialize};

use crate::ease::WeeklyReport;

/// Written in place of a secret that is set. Sent back unchanged it keeps the one there is.
pub const SECRET_KEPT: &str = "********";

/// What a notice is about. Its text names computers and jobs, never a path or a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeEvent {
    BackupFailed,
    /// It ended, but some files could not be read.
    BackupGaps,
    /// No good backup of a job for [`NoticeSettings::overdue_days`], or for the longest time between
    /// two planned ones and a day more, whichever is longer. Never without a schedule.
    BackupOverdue,
    /// Unusually many files changed or went at once.
    MassChange,
    /// The check of the store found damage.
    StoreDamaged,
    CopyFailed,
    /// Less than a tenth of the disk, or less than 10 GiB, is free.
    DiskLow,
    /// A trial could not restore a file, or it was not the same.
    TrialFailed,
    /// The backups of a computer need 80 % of its limit. Told again only after they needed less than
    /// 75 %.
    QuotaNear,
    /// A folder of a job had files in the backup before and has none now ([`ConcernKind::FolderEmpty`]).
    FolderEmpty,
    /// A job found nothing new for weeks ([`ConcernKind::NothingNew`]).
    NothingNew,
    /// There is a newer version of the server. Told once for each, and it has no end.
    ServerUpdate,
    /// The emergency drill is due.
    DrillDue,
    /// Somebody asked for a shorter lock period, or none. Over once it is in force or withdrawn.
    LockLowering,
    /// Somebody made the lock period longer or turned it on. It has no end.
    LockRaised,
    /// The clock of the server jumped by more than a day. The lock period does not go by it, the
    /// times of the backups do.
    ClockJumped,
    /// Somebody made a rescue code: whoever has it can read every image of the computer. It has no end.
    RescueCode,
    /// A boot stick used the code and reads the images from now on. It has no end.
    RescueUsed,
    /// Somebody showed the right password and then several wrong codes. Told once a day at most. It has
    /// no end.
    PasswordKnown,
    /// A member was added, or invited to set a new password. It has no end.
    MemberAdded,
    /// The admin deleted backups, a job or a computer. It has no end.
    BackupsDeleted,
    /// The second copy got another place or none, or keeps what was deleted for fewer days. It has no
    /// end.
    CopyWeakened,
    /// A job keeps fewer backups, holds less, runs much more rarely, lost or changed a program that runs
    /// with it or was turned off, or the access of a computer was ended. It has no end.
    BackupsWeakened,
    /// The admin let a locked member in again or removed their second factor. It has no end.
    MemberAccess,
    /// A new device was connected. It has no end.
    DeviceAdded,
    /// The admin turned off the trials that are made by themselves. It has no end.
    TrialsOff,
    /// Somebody made a passkey, which signs in without the password. It has no end.
    PasskeyAdded,
    /// The admin made a link to a file or folder of a backup, for somebody without an account. It has no
    /// end.
    ShareCreated,
    /// The last word to a channel before it is taken out or changed, and to all when one of the
    /// events from [`NoticeEvent::LockLowering`] on is told of no more, but for the clock. Always sent and never one of [`NoticeSettings::events`].
    NoticesChanged,
    /// The report of the week. Set with [`NoticeSettings::weekly`] and never one of
    /// [`NoticeSettings::events`].
    Weekly,
}

/// `GET` and `PUT /api/v1/notices`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoticeSettings {
    /// At most [`MAX_CHANNELS`].
    pub channels: Vec<NoticeChannel>,
    pub events: Vec<NoticeEvent>,
    /// 1 to 90.
    pub overdue_days: u32,
    /// The language of the notices, one of the codes of the web interface.
    pub language: String,
    #[serde(default)]
    pub weekly: Option<WeeklyReport>,
}

pub const MAX_CHANNELS: usize = 10;

/// No `Debug`: it would show passwords and tokens.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NoticeChannel {
    Mail {
        host: String,
        port: u16,
        security: MailSecurity,
        /// Without a user the server does not sign in.
        user: Option<String>,
        /// [`SECRET_KEPT`] when one is set.
        password: Option<String>,
        from: String,
        to: Vec<String>,
    },
    Ntfy {
        /// The address of the server, such as `https://ntfy.sh`.
        url: String,
        topic: String,
        /// [`SECRET_KEPT`] when one is set.
        token: Option<String>,
    },
    /// `POST` of a [`WebhookNotice`]. The address may hold a secret, so it is only shown shortened:
    /// sent back as it was shown it stays.
    Webhook { url: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailSecurity {
    /// TLS from the first byte, usually port 465.
    Tls,
    /// STARTTLS, and never without it, usually port 587.
    Starttls,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookNotice {
    pub event: NoticeEvent,
    pub title: String,
    pub text: String,
    pub device_name: Option<String>,
    pub job_name: Option<String>,
    /// The member it is about, or `admin`.
    #[serde(default)]
    pub member_name: Option<String>,
    pub at: i64,
    /// The trouble is over.
    #[serde(default)]
    pub over: bool,
    /// A trial; `event` says nothing then.
    #[serde(default)]
    pub trial: bool,
}

/// Answer to `POST /api/v1/notices/test`, which takes [`NoticeSettings`] and saves nothing: one
/// entry per channel, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeTest {
    /// `None` when the notice was taken, else why not, in English and without a secret.
    pub errors: Vec<Option<String>>,
}

/// `PUT /api/v1/check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckSettings {
    /// Days from the start of one check to the next, 1 to 365; `None` switches it off.
    pub every_days: Option<u32>,
}

/// `GET /api/v1/check`. `POST /api/v1/check/start` begins one now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckStatus {
    pub settings: CheckSettings,
    pub running: Option<CheckProgress>,
    /// The last one that went through.
    pub last: Option<CheckResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckProgress {
    pub started_at: i64,
    pub checked: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub started_at: i64,
    pub finished_at: i64,
    pub checked: u64,
    pub bytes: u64,
    /// Chunks and lists that were damaged or gone and came back from the second copy.
    pub repaired: u64,
    /// Those that are still damaged or gone.
    pub damaged: u64,
    /// The backups that need one of them, newest first, at most [`MAX_DAMAGED_SNAPSHOTS`].
    pub snapshots: Vec<i64>,
}

pub const MAX_DAMAGED_SNAPSHOTS: usize = 100;

/// Where the second copy goes. No `Debug`: it would show the key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CopyTarget {
    /// The folder the server's `HANGAR_BACKUP_COPY` names, such as a USB disk or a NAS. The web
    /// interface cannot name another one.
    Folder,
    S3 {
        endpoint: String,
        region: String,
        bucket: String,
        /// Put before every name, without a slash at either end; may be empty.
        prefix: String,
        access_key: String,
        /// [`SECRET_KEPT`] when one is set.
        secret_key: String,
    },
}

/// `PUT /api/v1/copy`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopySettings {
    /// `None` switches the copy off and deletes nothing there.
    pub target: Option<CopyTarget>,
    /// What the server deleted stays in the copy for so many days, 0 to 365.
    pub keep_deleted_days: u32,
}

/// What was deleted still stays in the copy for `days`, up to `from` (seconds since 1970). Then
/// [`CopySettings::keep_deleted_days`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyLowering {
    pub days: u32,
    pub from: i64,
}

/// `GET /api/v1/copy`. `POST /api/v1/copy/start` begins one now.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyStatus {
    pub settings: CopySettings,
    /// Fewer days wait until those of before have passed.
    pub lowering: Option<CopyLowering>,
    /// Whether the server has a folder for [`CopyTarget::Folder`].
    pub folder_available: bool,
    pub running: Option<CheckProgress>,
    /// Whether the server still has to look at a new place, before which nobody can tell what is
    /// there.
    pub looking: bool,
    /// When the copy last held every backup there was.
    pub complete_at: Option<i64>,
    /// How many backups the copy holds.
    pub snapshots: u64,
    pub error: Option<CopyError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyError {
    /// The folder is empty or another disk is there. It is only filled after
    /// `POST /api/v1/copy/prepare`.
    NotPrepared,
    /// The folder or bucket holds the copy of another server. With the same key, also of a clone of
    /// this one or after `rebuild-database`, `POST /copy/prepare` takes it over.
    Foreign,
    Unreachable,
    Refused,
    Full,
    Failed,
}

/// Part of the overview: a job of which unusually many files changed at once. Until the admin
/// answers with `POST /api/v1/alarms/{id}/dismiss`, retention deletes no backup of the job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alarm {
    /// The run that showed it.
    pub id: i64,
    pub job_id: i64,
    pub at: i64,
    pub changed: u64,
    pub removed: u64,
    /// Files in the backup it was compared with.
    pub total: u64,
    /// The backup it was compared with, as long as that is there: the one before, or an older one.
    pub before: Option<i64>,
}

/// A job whose backups end well and yet may no longer hold what they should. Unlike an [`Alarm`] it
/// holds nothing back. It is gone by itself once it is no longer so, or with
/// `POST /api/v1/concerns/{id}/dismiss` until it comes anew.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Concern {
    pub id: i64,
    pub job_id: i64,
    /// The start of the backup that showed it; of `nothing_new` that of the first one without anything
    /// new.
    pub at: i64,
    pub what: ConcernKind,
    /// For [`ConcernKind::FolderEmpty`], the path of the job.
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConcernKind {
    /// A path of the job had files in the backup before and has none now.
    FolderEmpty,
    /// Nothing was new or changed for weeks, although there used to be something nearly each time.
    NothingNew,
}

/// `PUT /api/v1/snapshots/{id}/keep`: retention never deletes it. `DELETE` ends that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepRequest {
    /// Why, such as "before the update": 1 to [`MAX_KEEP_CHARS`] characters.
    pub label: String,
}

pub const MAX_KEEP_CHARS: usize = 100;

/// `POST /api/v1/snapshots/delete`: several at once, at most [`MAX_DELETE`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteSnapshots {
    pub ids: Vec<i64>,
}

pub const MAX_DELETE: usize = 1000;

/// Answer to it. One that cannot go does not keep the others; one that is gone already counts as
/// deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletedSnapshots {
    pub deleted: Vec<i64>,
    pub refused: Vec<RefusedDelete>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedDelete {
    pub id: i64,
    pub reason: RefusedReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedReason {
    /// A device restores from it.
    Restoring,
    /// The admin keeps it, see [`KeepRequest`].
    Kept,
    /// The lock period has not passed yet, see `people::LockStatus`.
    Locked,
}

/// Answer to `GET /api/v1/statistics/storage?days=&offset_minutes=`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageFigures {
    /// What the store took at the end of each day it was measured, oldest first.
    pub days: Vec<StorageDay>,
    /// Every job with its backups, the largest first.
    pub jobs: Vec<JobStorage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageDay {
    /// Days since 1970, by the clock of whoever asks.
    pub day: i64,
    pub stored_bytes: u64,
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStorage {
    pub job_id: i64,
    pub device_id: i64,
    pub snapshots: u64,
    /// Plain size of the files in its newest backup.
    pub latest_bytes: u64,
    /// What its backups of the period sent that the server did not have.
    pub bytes_uploaded: u64,
}

/// Answer to `GET /api/v1/devices/{id}/versions?path=<file>`: the states of one file over all
/// backups of the device, newest first, each once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersions {
    pub versions: Vec<FileVersion>,
    /// Whether older backups were not looked at.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersion {
    /// The newest backup that has it.
    pub snapshot_id: i64,
    pub job_id: i64,
    pub backed_up_at: i64,
    pub size: u64,
    pub modified_ns: i64,
}

/// `GET /api/v1/second-factor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondFactor {
    pub enabled: bool,
    pub recovery_codes_left: u32,
}

/// Answer to `POST /api/v1/second-factor/begin`, asked with the password. Nothing is switched on
/// until `POST /api/v1/second-factor/confirm` brings a right code.
#[derive(Clone, Serialize, Deserialize)]
pub struct SecondFactorSecret {
    /// Base32, for typing it in.
    pub secret: String,
    /// `otpauth://`, for a QR code.
    pub uri: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecondFactorCode {
    pub code: String,
}

/// Answer to `confirm`: shown once.
#[derive(Clone, Serialize, Deserialize)]
pub struct RecoveryCodes {
    pub codes: Vec<String>,
}

/// `POST /api/v1/login`. Without the code the answer is 401 `code_needed` when the password is
/// right and the second factor is on.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub password: String,
    #[serde(default)]
    pub code: Option<String>,
}

/// Answer to `POST /api/v1/devices/{id}/hooks`: the names of the programs in the hook folder of
/// the device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookList {
    pub names: Vec<String>,
    /// The folder, for the admin to put one there.
    pub folder: String,
}
