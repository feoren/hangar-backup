//! What the web interface asks the server, below `/api/v1`. Times are seconds since 1970 (UTC).
//! `web/src/api.ts` mirrors these types.

use serde::{Deserialize, Serialize};

use crate::agent::{BrowseEntry, CommandResult, Existing, Platform, RestoreTarget};
use crate::{BackupKind, EntryKind, RunState, RunStats, Trigger, Warning};

/// Every error body. `code` is stable and translated by the web interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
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
    pub server_version: String,
    /// Whether the admin has saved the recovery key; the interface reminds until then. Always
    /// false while signed out.
    pub recovery_key_saved: bool,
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
}

/// Answer to `POST /api/v1/enrollments`: the text the admin hands to the agent. See
/// [`crate::Invite`]. Has no `Debug`, which would show the code.
#[derive(Clone, Serialize, Deserialize)]
pub struct Enrollment {
    pub invite: String,
    pub expires_at: i64,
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
    /// Only in [`RunDetails`].
    pub message: Option<String>,
    /// Whether its snapshot is still there (retention or the admin may have deleted it).
    pub restorable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDetails {
    #[serde(flatten)]
    pub run: Run,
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

/// `POST /api/v1/snapshots/{id}/restore`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreRequest {
    /// The device that writes the files; by default the one they came from.
    pub device_id: Option<i64>,
    pub paths: Vec<String>,
    pub target: RestoreTarget,
    pub existing: Existing,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowseResponse {
    pub entries: Vec<BrowseEntry>,
}

/// `GET /api/v1/overview`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Overview {
    pub devices: u64,
    pub devices_online: u64,
    pub jobs: u64,
    pub snapshots: u64,
    /// Plain size of all files over all snapshots, against what they take on disk.
    pub source_bytes: u64,
    pub stored_bytes: u64,
    pub free_bytes: Option<u64>,
    pub running: Vec<Run>,
    pub recent: Vec<Run>,
}

/// `POST /api/v1/recovery-key`, asked with the password.
#[derive(Clone, Serialize)]
pub struct RecoveryKey {
    pub key: String,
}
