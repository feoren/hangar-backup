//! Types of the web interface for getting files back with ease, setting up and running it all
//! (ADR 0007), below `/api/v1`.

use serde::{Deserialize, Serialize};

use crate::admin::SnapshotEntryKind;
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
    /// nothing about the backup: the device had no room or was busy, did not answer
    /// ([`crate::reason::TRIAL_UNANSWERED`]), or has none of the files drawn any more as they were
    /// backed up ([`crate::reason::TRIAL_UNPROVEN`]), or the server could not read the list. It is
    /// tried again the next day.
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
/// that was seen, up to [`MAX_TRIAL_FILE_BYTES`].
pub const MAX_TRIAL_FILES: usize = 5;
pub const MAX_TRIAL_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_TRIAL_FILE_BYTES: u64 = 1024 * 1024 * 1024;
/// So many files are drawn for a trial. One that has changed since at the device is passed over, see
/// [`crate::proof`].
pub const MAX_TRIAL_CANDIDATES: usize = 15;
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

/// `PUT /devices/{id}/pause`; `DELETE` goes on. The server counts by its own clock, so the browser
/// says for how long and not until when.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseRequest {
    /// 1 to [`MAX_PAUSE_MINUTES`]; `None` until somebody goes on.
    pub minutes: Option<u32>,
}

pub const MAX_PAUSE_MINUTES: u32 = 7 * 24 * 60;

/// The computer makes no backups for now. Neither its schedule nor a drive starts one, a running one
/// is held and goes on later; a restore is never held up. Not the same as a job that is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub since_ms: i64,
    /// By the clock of the server; `None` until somebody goes on.
    pub until_ms: Option<i64>,
    pub by: PausedBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PausedBy {
    Admin,
    /// Somebody at the computer, with the icon.
    Device,
}

/// `PUT /devices/{id}/wake`: whether the computer wakes from sleep for its schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WakeRequest {
    pub wake: bool,
}

/// `Device.update`: a newer agent the server has for it. `POST /devices/{id}/update` orders it. Only
/// for agents that report [`crate::agent::FEATURE_UPDATE`], and only the device decides whether the
/// signature is good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUpdate {
    pub version: String,
    /// While an order for it is open or since the last one failed.
    pub order: Option<UpdateOrder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdateOrder {
    /// The device has not taken it, or waits for a backup to end.
    Waiting,
    Failed {
        at_ms: i64,
        reason: Option<Reason>,
    },
}

/// What lies beside a program of a release as `<name>.sig`, as JSON. The signature is Ed25519 over
/// [`SignedProgram::message`]; its key never lies on a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedProgram {
    /// The name of the file, such as `hangar-backup-agent-windows-x86_64.exe`: it says for which
    /// system the program is, so none passes for another.
    pub name: String,
    pub version: String,
    pub size: u64,
    /// SHA-256 in hex, lower case.
    pub sha256: String,
    /// In hex, lower case.
    pub signature: String,
}

impl SignedProgram {
    /// The bytes the signature covers. No part can hold a line break, see
    /// [`SignedProgram::is_well_formed`], so no two programs share a message.
    pub fn message(&self) -> Vec<u8> {
        let Self {
            name,
            version,
            size,
            sha256,
            ..
        } = self;
        format!("hangar-backup program 1\n{name}\n{version}\n{size}\n{sha256}\n").into_bytes()
    }

    /// Whether it can be one at all. Checked before the signature.
    pub fn is_well_formed(&self) -> bool {
        let is_hex = |text: &str, len: usize| {
            text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        let is_word = |text: &str, max: usize| {
            let sound = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+');
            (1..=max).contains(&text.len()) && text.bytes().all(sound)
        };
        is_word(&self.name, 100)
            && is_word(&self.version, 40)
            && (1..=MAX_PROGRAM_BYTES).contains(&self.size)
            && is_hex(&self.sha256, 64)
            && is_hex(&self.signature, 128)
    }
}

pub const MAX_PROGRAM_BYTES: u64 = 256 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    fn program() -> SignedProgram {
        SignedProgram {
            name: "hangar-backup-agent-linux-x86_64".into(),
            version: "0.2.0".into(),
            size: 7,
            sha256: "ab".repeat(32),
            signature: "0f".repeat(64),
        }
    }

    #[test]
    fn the_signature_covers_every_part() {
        let whole = program();
        let hash = "ab".repeat(32);
        let expected = format!(
            "hangar-backup program 1\nhangar-backup-agent-linux-x86_64\n0.2.0\n7\n{hash}\n"
        );
        assert_eq!(whole.message(), expected.into_bytes());
    }

    #[test]
    fn a_part_that_could_pass_for_two_is_refused() {
        assert!(program().is_well_formed());
        let spoilt: [fn(&mut SignedProgram); 7] = [
            |p| p.name = "a\n0.3.0".into(),
            |p| p.name = "../agent".into(),
            |p| p.version = String::new(),
            |p| p.version = "0.2.0\n".into(),
            |p| p.size = 0,
            |p| p.sha256 = "AB".repeat(32),
            |p| p.signature.truncate(10),
        ];
        for spoil in spoilt {
            let mut program = program();
            spoil(&mut program);
            assert!(!program.is_well_formed(), "{program:?}");
        }
    }
}
