//! What the web interface asks the server, below `/api/v1`. Times are seconds since 1970 (UTC).
//! `web/src/api.ts` mirrors these types.

use serde::{Deserialize, Serialize};

use crate::agent::{BrowseEntry, CommandResult, DeviceLimits, Existing, Platform, RestoreTarget};
use crate::disk::DiskId;
use crate::ease::{AgentUpdate, Pause, Quota};
use crate::watch::Alarm;
use crate::{BackupKind, EntryKind, Reason, RunState, RunStats, Target, Trigger, Warning};

/// Every error body. `code` is stable and translated by the web interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    /// With `locked`: when what stands in the way can be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
}

/// `GET /api/v1/session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// No admin password yet; setting it needs the setup code from the server's log.
    Setup,
    SignedOut,
    SignedIn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub state: SessionState,
    /// Only for whoever is signed in: nobody else needs to know it.
    pub server_version: Option<String>,
    /// Whether the admin has saved the recovery key; the interface reminds until then. Always
    /// false while signed out.
    pub recovery_key_saved: bool,
    /// Only for whoever is signed in.
    #[serde(default)]
    pub role: Option<crate::people::Role>,
    /// Of the member who is signed in.
    #[serde(default)]
    pub name: Option<String>,
    /// Whether there are members, so signing in asks for a name.
    #[serde(default)]
    pub has_members: bool,
}

/// The answer to `POST /api/v1/setup`, `/login` and `/join`. Without `Debug`, for the secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct SignedIn {
    /// Goes along with every request as `x-hangar-backup-session`: the cookie alone opens nothing.
    pub secret: String,
}

/// `POST /api/v1/tickets`: for what the browser loads by itself, without that header.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TicketRequest {
    /// Path and query below `/api/v1`, exactly as they will be asked for.
    pub address: String,
}

/// The answer. It goes at the end of the address, as the last parameter `ticket`: for one GET
/// within a minute. Without `Debug`, for the ticket.
#[derive(Clone, Serialize, Deserialize)]
pub struct Ticket {
    pub ticket: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupRequest {
    pub setup_code: String,
    pub password: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordRequest {
    pub password: String,
}

/// `POST /api/v1/password`.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordChange {
    pub old: String,
    pub new: String,
    /// While the second factor is on: from the app, or a recovery code.
    #[serde(default)]
    pub code: Option<String>,
}

/// `PATCH /api/v1/devices/{id}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceName {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub platform: Platform,
    pub os_version: String,
    pub agent_version: String,
    pub enrolled_at: i64,
    pub last_seen_at: Option<i64>,
    pub online: bool,
    /// Whether the agent can restore with [`Existing::KeepBoth`]. Known after its first poll;
    /// the server refuses that choice for a device that cannot.
    pub can_keep_both: bool,
    /// Whether the agent can back up and write back images (ADR 0005). Known after its first
    /// poll; the server refuses both for a device that cannot.
    pub can_image: bool,
    /// Whether it lists its disks and finds the one of a job by its serial number and size.
    #[serde(default)]
    pub can_disks: bool,
    /// Whether the agent runs programs around a backup, and whether it keeps to limits (ADR 0006).
    #[serde(default)]
    pub can_hooks: bool,
    #[serde(default)]
    pub can_limit: bool,
    /// Whether its agent names the usual folders and the drives, see [`crate::ease::Suggestions`].
    #[serde(default)]
    pub can_folders: bool,
    /// Whether its agent can back up when a drive is connected, see [`crate::OnConnect`].
    #[serde(default)]
    pub can_drives: bool,
    /// Whether the agent can try out a restore (ADR 0007).
    #[serde(default)]
    pub can_try: bool,
    /// Whether members can restore onto it, see [`crate::agent::FEATURE_NO_LINKS`].
    #[serde(default)]
    pub can_no_links: bool,
    /// Its access was taken away with `DELETE /devices/{id}/access`; its backups stay.
    #[serde(default)]
    pub detached: bool,
    #[serde(default)]
    pub limits: DeviceLimits,
    #[serde(default)]
    pub can_pause: bool,
    #[serde(default)]
    pub pause: Option<Pause>,
    #[serde(default)]
    pub can_wake: bool,
    #[serde(default)]
    pub wake: bool,
    #[serde(default)]
    pub quota: Option<Quota>,
    #[serde(default)]
    pub update: Option<AgentUpdate>,
    /// Whether the agent answers [`crate::measure::MeasureRequest`] and [`crate::measure::CoverRequest`].
    #[serde(default)]
    pub can_measure: bool,
    #[serde(default)]
    pub look: crate::upkeep::DeviceLook,
}

/// Answer to `POST /api/v1/enrollments`: the text the admin hands to the agent. See
/// [`crate::Invite`]. Has no `Debug`, which would show the code.
#[derive(Clone, Serialize, Deserialize)]
pub struct Enrollment {
    pub invite: String,
    pub expires_at: i64,
}

/// Answer to `GET /api/v1/downloads`: the systems whose agent the server can hand out (ADR 0004).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Downloads {
    pub targets: Vec<Target>,
    /// `sha256//` and the base64 of the SHA-256 of the public key of the server's own certificate,
    /// for `curl --pinnedpubkey`; none behind a proxy with a certificate of its own.
    pub pin: Option<String>,
    /// SHA-256 of the whole certificate, for comparing by eye: 64 small hex digits without a sign in
    /// between, as the log of the server says it at the start; none as above.
    pub fingerprint: Option<String>,
}

/// `POST /api/v1/installers/{target}`: the invite to append to the agent. No `Debug`, which would show
/// the code.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallerRequest {
    pub invite: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: i64,
    pub job_id: i64,
    pub job_name: String,
    pub device_id: i64,
    pub device_name: String,
    pub kind: BackupKind,
    pub trigger: Trigger,
    pub state: RunState,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub stats: RunStats,
    pub current_path: Option<String>,
    /// While it runs: how much it will be about, from the newest backup of the job or what the device
    /// counted. `None` when nobody knows yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Expected>,
    /// It runs, and waits for the end of a pause.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// It failed only because a pause ended it, and is made after the pause: no trouble.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub postponed: bool,
    /// Only in [`RunDetails`].
    pub message: Option<String>,
    /// Whether its snapshot is still there (retention or the admin may have deleted it).
    pub restorable: bool,
    /// Whether the job backs up an image: its snapshot has blocks and no files, so there is
    /// nothing to browse, and it goes back with `restore-image`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image: bool,
    /// Why the admin keeps its snapshot, see [`crate::watch::KeepRequest`].
    #[serde(default)]
    pub kept: Option<String>,
    /// Until when nobody can delete its snapshot, see [`crate::people::LockRequest`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked_until: Option<i64>,
    /// Whether the check of the store found damage in its snapshot that is still there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub damaged: bool,
}

/// Files and their plain size a running backup will go through, not how much of it is new.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Expected {
    pub files: u64,
    pub bytes: u64,
    /// When the server last heard how far it is, in milliseconds. The speed is the difference
    /// between two answers with another `heard_ms`.
    pub heard_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDetails {
    #[serde(flatten)]
    pub run: Run,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    pub warnings: Vec<Warning>,
}

/// Answer to `GET /api/v1/snapshots/{id}/entries?path=<folder>&after=<path>`: what lies directly in
/// one folder; without a path what the snapshot starts with.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotFolder {
    pub entries: Vec<SnapshotEntry>,
    /// Set when there is more: the next question names it as `after`.
    pub next: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotEntry {
    pub path: String,
    pub name: String,
    #[serde(flatten)]
    pub kind: SnapshotEntryKind,
    pub modified_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SnapshotEntryKind {
    File { size: u64 },
    Directory,
    Symlink { target: String },
}

impl From<&EntryKind> for SnapshotEntryKind {
    fn from(kind: &EntryKind) -> Self {
        match kind {
            EntryKind::File { size, .. } => Self::File { size: *size },
            EntryKind::Directory => Self::Directory,
            EntryKind::Symlink { target, .. } => Self::Symlink {
                target: target.clone(),
            },
        }
    }
}

/// Answer to `GET /api/v1/snapshots/{id}/search?q=<text>&path=<folder>&after=<path>&limit=<n>`:
/// the files, folders and links whose name holds `q`, in the order of the file list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotSearch {
    pub entries: Vec<SnapshotEntry>,
    /// Set when the search is not at its end: the next question names it as `after`. It is the
    /// last entry looked at, not the last found, so an answer may hold few entries or none and
    /// still have one.
    pub next: Option<String>,
}

/// Most entries in one answer of the search; asking for more gets this many.
pub const MAX_SEARCH_ENTRIES: usize = 500;
/// Entries in one answer when `limit` is missing.
pub const DEFAULT_SEARCH_ENTRIES: usize = 100;
/// Longest text to search for, in characters.
pub const MAX_SEARCH_CHARS: usize = 255;

/// `POST /api/v1/snapshots/{id}/restore`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreRequest {
    /// The device that writes the files; by default the one they came from.
    pub device_id: Option<i64>,
    pub paths: Vec<String>,
    pub target: RestoreTarget,
    pub existing: Existing,
    /// For [`Existing::KeepBoth`]: the word in the brackets of a copy's name, in the language of
    /// the interface, such as `restored`; it passes [`crate::copy::is_copy_label`]. `restored`
    /// when it is missing. The date after it is the day the order is given.
    #[serde(default)]
    pub copy_label: Option<String>,
    /// How far the clock of the browser is ahead of UTC, in minutes, which decides the day in the
    /// copy's name. At most 14 hours either way.
    #[serde(default)]
    pub offset_minutes: i32,
}

/// `POST /api/v1/snapshots/{id}/restore-image`: writes the image of a snapshot to a file or device
/// of a device. The target is what the admin chose and nothing else is ever written.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageRestoreRequest {
    /// The device that writes the image; by default the one it came from.
    pub device_id: Option<i64>,
    /// A file or device in the form of that device, see [`crate::image::validate_image_path`].
    pub target: String,
    /// Whether a target that is there already may be written over. A new file needs no yes.
    #[serde(default)]
    pub overwrite: bool,
    /// The target is this whole disk of the device; then `overwrite` has to be set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskId>,
}

impl ImageRestoreRequest {
    /// A disk is there already, so it is only written with an explicit yes.
    pub fn is_consistent(&self) -> bool {
        self.disk
            .as_ref()
            .is_none_or(|disk| disk.is_valid() && self.overwrite)
    }
}

/// `POST /api/v1/jobs/{id}/run`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunJobRequest {
    pub kind: BackupKind,
}

/// A command given to a device, for the interface to follow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandStatus {
    pub id: i64,
    /// `None` while the device has not answered.
    pub result: Option<CommandResult>,
}

/// One entry of `GET /api/v1/restores`: the restores still open and those of the last days.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Restore {
    /// Of its command, which says more about how it went.
    pub id: i64,
    pub snapshot_id: i64,
    /// The job the snapshot is of, and when that was made.
    pub job_name: String,
    pub snapshot_at: i64,
    /// The device that writes the files.
    pub device_id: i64,
    pub device_name: String,
    pub ordered_at: i64,
    /// `Running` also while it waits, `Warnings` when some files could not be restored.
    pub state: RunState,
    /// Files that were there already and stayed as they were.
    pub kept: u64,
    /// How far a restore that runs has come; `None` while it waits, once it is over, and for an
    /// agent that does not tell.
    pub progress: Option<RestoreProgress>,
    /// Whether a boot stick wrote it, which nobody ordered here and which tells no progress.
    #[serde(default)]
    pub rescue: bool,
    /// The disk the boot stick says it wrote; `None` until it says how it went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rescue_disk: Option<DiskId>,
}

/// What a running restore has done so far. The files that count are those written, left alone
/// and failed together; `files` and `bytes` alone are what was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreProgress {
    pub files: u64,
    pub bytes: u64,
    pub kept: u64,
    pub failed: u64,
    /// Files and links the order takes, and the size of the files, once the server has counted
    /// them in the file list. `None` until then or when it cannot.
    pub total_files: Option<u64>,
    pub total_bytes: Option<u64>,
}

/// `POST /api/v1/devices/{id}/browse`. No `GET`: it makes the device do something.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowseRequest {
    /// `None` for where everything begins: the drives or `/`.
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowseResponse {
    pub entries: Vec<BrowseEntry>,
    /// Whether the folder holds more than one answer does.
    pub more: bool,
}

/// `GET /api/v1/overview`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub snapshots: u64,
    /// Plain size of all files over all snapshots, against what they take on disk.
    pub source_bytes: u64,
    /// `None` until it is measured for the first time, then a few minutes old at most.
    pub stored_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    /// Set while the server cannot give back the space of deleted backups.
    pub sweep_blocked: Option<SweepBlocked>,
    /// Whether the retention rests because the database was older than the backups, until
    /// `POST /api/v1/retention/resume`.
    pub retention_held: bool,
    /// Backups ordered that have not begun.
    pub waiting: Vec<WaitingRun>,
    pub running: Vec<Run>,
    /// The last run of every job that has ended.
    pub latest: Vec<Run>,
    /// The runs that ended in the last [`HISTORY_DAYS`] days, oldest first.
    pub history: Vec<PastRun>,
    /// The open ones, newest first.
    #[serde(default)]
    pub alarms: Vec<Alarm>,
    #[serde(default)]
    pub concerns: Vec<crate::watch::Concern>,
}

pub const HISTORY_DAYS: u64 = 30;

/// `GET /api/v1/statistics`: what the runs of the last days did, added up per day and device.
/// Days without a run are missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayFigures {
    /// Days since 1970, by the clock of whoever asks.
    pub day: i64,
    pub device_id: i64,
    /// Runs by how they ended; what was cancelled or still runs does not count. One with every file
    /// counts as `succeeded`, also when the program after it failed or a file changed while it was
    /// read.
    pub succeeded: u64,
    pub warnings: u64,
    pub failed: u64,
    /// What the server did not have yet.
    pub bytes_uploaded: u64,
}

pub const MAX_STATISTICS_DAYS: u32 = 366;

/// The server deletes nothing while it does not know what a snapshot needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SweepBlocked {
    /// The damaged snapshot, when deleting that one helps. The server's log says more.
    pub snapshot_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitingRun {
    pub command_id: i64,
    pub job_id: i64,
    pub kind: BackupKind,
    /// Whether the device has the order and is busy with something else.
    pub taken: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastRun {
    pub id: i64,
    pub job_id: i64,
    pub kind: BackupKind,
    pub state: RunState,
    pub started_at: i64,
    /// `false` as well once its snapshot is deleted.
    pub restorable: bool,
    /// 0 with the state `warnings`: every file is there, and only the program after it failed or a
    /// file changed while it was read.
    pub files_skipped: u64,
    /// As in [`Run::damaged`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub damaged: bool,
    /// As [`Run::postponed`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub postponed: bool,
}

/// `POST /api/v1/recovery-key`, asked with the password.
#[derive(Clone, Serialize)]
pub struct RecoveryKey {
    pub key: String,
}
