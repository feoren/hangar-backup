//! Types of the web interface for getting files back with ease, setting up and running it all
//! (ADR 0007), below `/api/v1`.

use serde::{Deserialize, Serialize};

use crate::admin::SnapshotEntryKind;
use crate::agent::Platform;
use crate::{Job, Reason};

/// `PUT /trials`: how often every job proves that it restores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialSettings {
    /// 1 to 365; `None` for only by hand.
    pub every_days: Option<u16>,
}

/// Answer to `GET /trials`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialStatus {
    pub settings: TrialSettings,
    /// The last trial of every job that had one.
    pub jobs: Vec<TrialResult>,
}

/// How the last trial of a job went. `POST /jobs/{id}/trial` orders one and answers
/// `CommandStatus`. The server picks a few files at random, the device restores them into its own
/// closed folder, compares and deletes them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialResult {
    pub job_id: i64,
    pub snapshot_id: i64,
    pub finished_at: i64,
    /// Restored and the same as in the backup.
    pub files: u64,
    pub bytes: u64,
    /// Not restored, or not the same.
    pub failed: u64,
    /// Why it ended before it was through. With `failed` 0 it could not be tried, which says
    /// nothing about the backup: the device had no room or was busy, or the server could not read
    /// the list. It is tried again the next day.
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

/// Answer to `GET /snapshots/{id}/changes?since=<older>&cursor=`: both of one job. One request
/// does a bounded piece of work, so there may be no change in it although `next` is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesPage {
    /// In the order of the lists, at most [`MAX_CHANGES`].
    pub changes: Vec<Change>,
    /// The `cursor` of the next request; `None` at the end.
    pub next: Option<String>,
}

pub const MAX_CHANGES: usize = 500;

/// What a trial takes at most; a job with larger files only is tried with the smallest one
/// that was seen.
pub const MAX_TRIAL_FILES: usize = 5;
pub const MAX_TRIAL_BYTES: u64 = 200 * 1024 * 1024;
/// A file with more names in its path, or a longer one, is not drawn for a trial. The agent puts the
/// files into a folder of its own and takes 128 names at most with that folder, so the trial of a
/// sound backup would fail there. Both leave room for wherever that folder lies, also on macOS, where
/// a path has 1023 bytes at most.
pub const MAX_TRIAL_NAMES: usize = 100;
pub const MAX_TRIAL_PATH_BYTES: usize = 800;

/// How much of a text `GET /snapshots/{id}/preview` sends, and how large a picture or PDF may be.
pub const MAX_PREVIEW_TEXT: u64 = 1024 * 1024;
pub const MAX_PREVIEW_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub what: ChangeKind,
    /// As it is in the newer backup, for a removed one as it was in the older.
    #[serde(flatten)]
    pub kind: SnapshotEntryKind,
    /// Of a file that changed.
    pub size_before: Option<u64>,
    pub modified_ns: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Changed,
    Removed,
}

/// Answer to `GET /devices/{id}/search?q=&cursor=`: over all backups of the device, the newest
/// first. One request does a bounded piece of work, as with [`ChangesPage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSearch {
    pub found: Vec<FoundFile>,
    pub next: Option<String>,
    /// How far it is, in backups.
    pub searched: u64,
    pub total: u64,
    /// A list this answer went through is damaged: there may be more than what was found.
    pub incomplete: bool,
}

/// A path is told once, with the newest backup that has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundFile {
    pub path: String,
    #[serde(flatten)]
    pub kind: SnapshotEntryKind,
    pub modified_ns: i64,
    pub snapshot_id: i64,
    pub job_id: i64,
    pub backed_up_at: i64,
    /// Whether the newest backup of the job has it still.
    pub in_newest: bool,
}

/// `POST /devices/{id}/move`: takes over the jobs of this device on another one of the same
/// platform. This device and its backups stay as they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveRequest {
    pub to_device: i64,
    pub jobs: Vec<i64>,
    /// For a user folder that has another name there.
    pub folder: Option<MovedFolder>,
    /// Whether the files of the newest backups are restored there as well. What is there stays.
    pub restore: bool,
    /// Drawn by the browser for each move, 16 to 64 letters, digits and `-`. A browser sends a
    /// request again by itself when the line breaks; the same id gets the same answer and makes
    /// nothing twice, for a day at least.
    pub request_id: String,
}

/// What lies in or below `from` belongs in or below `to`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovedFolder {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveAnswer {
    /// The new jobs, in the order asked for. They begin turned off while files are restored, so
    /// that no backup is made of a half filled folder; the server turns them on afterwards.
    pub jobs: Vec<i64>,
    /// The commands of the restores.
    pub restores: Vec<i64>,
}

/// One of the answer to `GET /jobs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedJob {
    #[serde(flatten)]
    pub job: Job,
    /// Only for a job that is off because of a move. `PUT /jobs/{id}` with `enabled` ends
    /// `restore_failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldJob>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldJob {
    /// The server turns it on when the restore is through.
    Restoring,
    /// Not everything was restored; only the admin turns it on.
    RestoreFailed,
}

/// Answer to `POST /devices/{id}/suggestions` (asks the device) and `GET` of the same (what it said
/// last, 404 when it never did).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestions {
    pub seen_ms: i64,
    pub folders: Vec<SuggestedFolder>,
    pub drives: Vec<SuggestedDrive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedFolder {
    #[serde(flatten)]
    pub folder: KnownFolder,
    pub covered: bool,
    /// The admin does not want to hear of it: `PUT /devices/{id}/suggestions/hidden`.
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedDrive {
    #[serde(flatten)]
    pub drive: Drive,
    pub covered: bool,
    pub hidden: bool,
}

/// `PUT /devices/{id}/suggestions/hidden`: what else nobody wants to hear of, and what somebody does
/// again. Paths not named stay as they are, also those of a drive that is not there just now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiddenSuggestions {
    #[serde(default)]
    pub hide: Vec<String>,
    #[serde(default)]
    pub show: Vec<String>,
}

/// A folder worth a backup, as the agent finds it. Only what is there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownFolder {
    pub kind: FolderKind,
    /// In the form of `Entry::path`.
    pub path: String,
    /// Whose it is.
    pub user: String,
    /// What to leave out of it, as patterns of the job settings: for [`FolderKind::Browser`] the
    /// folders of [`BROWSER_CACHES`] in it, each as `{path}/**/{name}`. The server drops all others.
    pub exclude: Vec<String>,
}

/// What browsers fetch or build again by themselves: names of folders.
pub const BROWSER_CACHES: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "cache2",
    "ShaderCache",
    "GrShaderCache",
    "CacheStorage",
    "Crashpad",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderKind {
    Documents,
    Pictures,
    Desktop,
    Music,
    Videos,
    Browser,
    SavedGames,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drive {
    pub path: String,
    pub label: Option<String>,
    /// Stays the same when the drive gets another letter; `None` when the system tells none.
    pub volume: Option<String>,
    pub removable: bool,
    /// The one with the system.
    pub system: bool,
    pub size: u64,
    pub free: u64,
}

/// Answer to `GET /jobs/{id}/large?path=`: what takes most room in the newest backup, directly
/// below `path` or the sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeFolders {
    pub snapshot_id: i64,
    /// The largest first, at most 50.
    pub items: Vec<LargeItem>,
    /// Plain size of everything below `path`.
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeItem {
    pub path: String,
    pub is_folder: bool,
    pub bytes: u64,
    pub files: u64,
}

/// `PUT /devices/{id}/quota`: how much the backups of a device may take; `None` for no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuotaRequest {
    pub bytes: Option<u64>,
}

/// `Device.quota`. Nothing is ever deleted for it: above it a new backup does not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub bytes: Option<u64>,
    /// What its backups need, as last measured. What two devices share counts for both.
    pub used_bytes: u64,
    pub measured_ms: Option<i64>,
}

pub const MIN_QUOTA: u64 = 1024 * 1024 * 1024;

/// `NoticeSettings.weekly`: when the report of the week goes out, by the clock of the admin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeeklyReport {
    /// 1 for Monday to 7 for Sunday.
    pub weekday: u8,
    pub hour: u8,
    /// Minutes east of UTC, as the browser had them.
    pub offset_minutes: i32,
}

/// `Device.update`: a newer agent the server has for it, with a signature that fits.
/// `POST /devices/{id}/update` orders it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUpdate {
    pub version: String,
    pub platform: Platform,
}
