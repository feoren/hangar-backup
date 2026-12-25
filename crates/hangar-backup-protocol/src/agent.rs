//! What the agent and the server say to each other, below `/agent/v1`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::disk::{DiskId, DiskInfo};
use crate::ease::{Drive, KnownFolder, Pause, PauseRequest};
use crate::image::ImagePage;
use crate::measure::{MeasureAnswer, MeasureRequest};
use crate::{
    is_below, BackupKind, ChunkId, Entry, EntryKind, Job, Reason, RunState, RunStats, Trigger,
    Warning,
};

/// A device's credential. Never printed: `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceToken(pub String);

impl fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceToken(hidden)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Windows,
    Linux,
    Macos,
}

/// `POST /agent/v1/enroll`, the only route without a token. The code works once; `Debug` is left
/// out because of it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollRequest {
    pub code: String,
    pub name: String,
    pub platform: Platform,
    pub os_version: String,
    pub agent_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnrollResponse {
    pub device_id: i64,
    pub token: DeviceToken,
}

/// Answer to `GET /agent/v1/poll?revision=<n>&agent_version=<v>&working=<ids>`, held open for up to
/// 25 seconds until there is something to say. `working` names the commands the agent is busy with,
/// separated by commas: they are not handed out again, and the server knows they are still alive.
/// `target` is the system and processor the agent was built for, such as `windows-x86_64`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollResponse {
    /// Set when the server's revision differs from the one the agent named.
    pub config: Option<AgentConfig>,
    /// Handed out again until the agent reports a result, so a command must tolerate that.
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub revision: i64,
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub limits: DeviceLimits,
    /// Whether the server reads [`crate::Reason`]. One of before 0.2.0 refuses the end of a run that
    /// has any, so the agent leaves them out without this.
    #[serde(default)]
    pub takes_reasons: bool,
    /// Whether the server knows of pauses: it takes [`DevicePause`] and [`Progress::held`].
    #[serde(default)]
    pub takes_pause: bool,
    #[serde(default)]
    pub pause: Option<Pause>,
    /// Whether to wake the computer for the schedule.
    #[serde(default)]
    pub wake: bool,
    /// Whether the server takes [`Progress::expected`].
    #[serde(default)]
    pub takes_expected: bool,
}

/// `PUT /agent/v1/pause`: somebody at the computer paused the backups or goes on. What was changed
/// last counts, so an agent without a connection tells it later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevicePause {
    /// `None` to go on. The time runs from the change, not from this request.
    pub pause: Option<PauseRequest>,
    /// How long ago it was changed; the clocks need not agree.
    pub seconds_ago: u64,
}

/// How much a device holds back, also `PUT /api/v1/devices/{id}/limits`. What somebody orders by
/// hand begins at once; the two conditions only put off what the schedule starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceLimits {
    /// Of what backups send, 64 to 10,000,000; `None` for as fast as it goes.
    pub upload_kib_per_second: Option<u32>,
    pub wait_on_battery: bool,
    /// Whether the schedule waits while the system calls its connection metered. Systems that do
    /// not tell count as not metered.
    pub wait_on_metered: bool,
}

pub const MIN_UPLOAD_KIB: u32 = 64;
pub const MAX_UPLOAD_KIB: u32 = 10_000_000;

impl DeviceLimits {
    pub fn is_valid(&self) -> bool {
        self.upload_kib_per_second
            .is_none_or(|rate| (MIN_UPLOAD_KIB..=MAX_UPLOAD_KIB).contains(&rate))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub id: i64,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// `Done` means the agent has taken the order, not that the backup is finished: the run
    /// itself tells how it goes.
    RunJob {
        job_id: i64,
        kind: BackupKind,
    },
    /// Lists one folder for the path picker; without a path the drives or `/`.
    Browse {
        path: Option<String>,
    },
    /// Names the disks of the computer, answered as [`CommandResult::Disks`] while somebody waits,
    /// like [`Action::Browse`]. Only for agents that report [`FEATURE_DISKS`].
    ListDisks,
    Restore(RestoreOrder),
    /// Writes an image back, byte for byte. Only agents that report [`FEATURE_IMAGE`] are given it.
    RestoreImage(ImageRestoreOrder),
    /// Lists the programs in the hook folder, answered as [`CommandResult::Browsed`] with the
    /// folder first and then the programs. Only for agents that report [`FEATURE_HOOKS`].
    ListHooks,
    /// Shows of a few files that the device still has them as they were backed up
    /// ([`crate::proof`]), restores those into a closed folder of the agent's own, compares content, size and
    /// time with the backup and deletes them again. Answered as [`CommandResult::Restored`], where
    /// `files` came back the same and `failed` did not. Only for agents that report
    /// [`FEATURE_TRIAL`].
    TryRestore {
        snapshot_id: i64,
        /// Files only, at most [`crate::ease::MAX_TRIAL_CANDIDATES`]. The agent goes through them
        /// in this order until [`crate::ease::MAX_TRIAL_FILES`] are proven.
        paths: Vec<String>,
        /// See [`RestoreOrder::platform`].
        platform: Platform,
    },
    /// Names the usual folders of everybody with a home at the device and its drives, answered as
    /// [`CommandResult::Folders`]. Only for agents that report [`FEATURE_FOLDERS`].
    ListFolders,
    /// Fetches the program of this version and its [`crate::ease::SignedProgram`] from
    /// `/downloads`, checks both and takes its place. `Done` comes from the new agent once it runs,
    /// `Failed` from the one that stays. Only for agents that report [`FEATURE_UPDATE`].
    UpdateAgent {
        version: String,
    },
    /// Counts what a job with these paths would take, looking at folders and metadata only,
    /// answered as [`CommandResult::Measured`] while somebody waits, like [`Action::Browse`]. Only
    /// for agents that report [`FEATURE_MEASURE`].
    Measure {
        request: MeasureRequest,
    },
    /// Names every file and link in this folder, or the file, with size and time of change, in
    /// pages of [`CoverPage`] and then [`CommandResult::Covered`]. No pattern leaves anything out.
    /// Only for agents that report [`FEATURE_MEASURE`].
    Cover {
        path: String,
    },
}

/// `POST /agent/v1/commands/{id}/listing`: some of what an [`Action::Cover`] found, in the order of
/// [`crate::compare_paths`] over all pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverPage {
    pub entries: Vec<CoverEntry>,
}

/// A file or a link that is there, or a place that could not be looked at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverEntry {
    pub path: String,
    #[serde(flatten)]
    pub found: CoverFound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoverFound {
    File { size: u64, modified_ns: i64 },
    Symlink { target: String },
    Unreadable,
}

/// Writes the image of a snapshot to a file or a device and reads it back to check every block.
/// What goes wrong is answered as [`CommandResult::Failed`], what went right as
/// [`CommandResult::Restored`] with the parts as `files` and the bytes written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRestoreOrder {
    pub snapshot_id: i64,
    /// The file or device that receives the image, in its own form; the admin chose it. See
    /// [`crate::image::validate_image_path`].
    pub target: String,
    /// Whether the target may be there already and be written over. Without it the agent refuses a
    /// target that exists. A device always exists, so it is written only when the admin said so.
    pub overwrite: bool,
    /// The target is this whole disk; `target` is where it was seen last. Always with
    /// `overwrite`. Without it a device is refused as a target. Only for agents that report
    /// [`FEATURE_DISKS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreOrder {
    pub snapshot_id: i64,
    /// Files and folders of the snapshot, at most [`MAX_RESTORE_PATHS`]; empty means everything.
    pub paths: Vec<String>,
    pub target: RestoreTarget,
    pub existing: Existing,
    /// The platform the snapshot comes from: it decides how its paths are to be read.
    pub platform: Platform,
    /// Whether this device made the snapshot itself. The numbers of owners mean the same people
    /// only then.
    pub same_device: bool,
    /// The text in the brackets of a copy that [`Existing::KeepBoth`] makes, such as `restored
    /// 2026-12-17`; it passes [`crate::copy::is_copy_suffix`]. The server sets it when it gives
    /// the order, so an order that comes again gives the same names. Only agents that report
    /// [`FEATURE_KEEP_BOTH`] are given an order with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_suffix: Option<String>,
    /// Follow no link at all, not even one above what was chosen or on the way to the folder: a
    /// member gave the order, and whoever uses the device could otherwise lead what the agent writes
    /// with its rights to another place. Only for agents that report [`FEATURE_NO_LINKS`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_links: bool,
}

/// What an agent can do that older ones cannot, named in the poll's `features`, separated by
/// commas. The server offers nothing to an agent that does not name it.
pub const FEATURE_KEEP_BOTH: &str = "keep_both";
/// Backs up the image of a source and writes it back (ADR 0005). Jobs with an image and restores of
/// one are offered to no other agent: it could not read them.
pub const FEATURE_IMAGE: &str = "image";
/// Runs programs before and after a backup (ADR 0006). Jobs with one are offered to no other agent.
pub const FEATURE_HOOKS: &str = "hooks";
/// Keeps to [`DeviceLimits`]. An older agent passes over them.
pub const FEATURE_LIMITS: &str = "limits";
/// Tries out whether a backup restores, see [`Action::TryRestore`] (ADR 0007), and shows before that
/// it has the files. An agent that only does the first says `trial` and is not asked: it would need
/// files in plain that nobody knows it has.
pub const FEATURE_TRIAL: &str = "trial_proof";
/// Restores to [`RestoreTarget::Moved`] (ADR 0007).
pub const FEATURE_MOVED: &str = "moved";
/// Keeps to [`RestoreOrder::no_links`] (ADR 0007). Members restore onto no other device.
pub const FEATURE_NO_LINKS: &str = "no_links";
/// The agent answers [`Action::ListFolders`].
pub const FEATURE_FOLDERS: &str = "folders";
/// The agent backs up when a drive is connected, see [`crate::OnConnect`].
pub const FEATURE_DRIVES: &str = "drives";
/// The agent keeps to [`AgentConfig::pause`] (ADR 0007).
pub const FEATURE_PAUSE: &str = "pause";
/// The agent can wake this computer, see [`AgentConfig::wake`].
pub const FEATURE_WAKE: &str = "wake";
/// The agent holds the public key of the releases and can replace itself.
pub const FEATURE_UPDATE: &str = "update";
/// Lists its disks, backs a whole one up and writes one back ([`crate::disk`]). On macOS the list
/// is empty.
pub const FEATURE_DISKS: &str = "disks";
/// The agent answers [`Action::Measure`] and [`Action::Cover`].
pub const FEATURE_MEASURE: &str = "measure";
/// Everything this version of the agent knows everywhere, as the poll names it.
pub const AGENT_FEATURES: &str =
    "keep_both,image,hooks,limits,trial_proof,moved,no_links,folders,drives,pause,disks,measure";

pub const MAX_RESTORE_PATHS: usize = 1000;

/// Why an entry belongs to a restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// Asked for, or inside a folder that was.
    Chosen,
    /// A folder on the way to something chosen. Needed to make it like it was if it is gone.
    OnTheWay,
}

/// Whether a restore of `paths` needs `entry`.
pub fn select(paths: &[String], entry: &Entry) -> Option<Selection> {
    let chosen = |path: &String| entry.path == *path || is_below(&entry.path, path);
    if paths.is_empty() || paths.iter().any(chosen) {
        return Some(Selection::Chosen);
    }
    let on_the_way =
        entry.kind == EntryKind::Directory && paths.iter().any(|path| is_below(path, &entry.path));
    on_the_way.then_some(Selection::OnTheWay)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RestoreTarget {
    /// Back to where the files came from.
    Original,
    /// Below this absolute folder.
    Folder { path: String },
    /// What lies in or below `from` goes in or below `to`, everything else back to where it came
    /// from. Both are absolute folders of the same platform. Only for agents that report
    /// [`FEATURE_MOVED`].
    Moved { from: String, to: String },
}

/// What happens to a file that is already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Existing {
    /// What is there stays; the file from the backup is not restored.
    Keep,
    Overwrite,
    /// What is there stays and the file from the backup comes beside it under a name with
    /// [`RestoreOrder::copy_suffix`]. A file that is there and has the size and time of the one in
    /// the backup is the same one: it needs no copy, and counts as `kept`.
    KeepBoth,
}

/// `POST /agent/v1/commands/{id}/result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum CommandResult {
    Done,
    Browsed {
        /// At most [`MAX_BROWSE_ENTRIES`].
        entries: Vec<BrowseEntry>,
        /// Whether the folder holds more than that.
        more: bool,
    },
    Restored {
        /// Files and links written, and the size of the files.
        files: u64,
        bytes: u64,
        /// Already there and left alone, as [`Existing::Keep`] asks, or the same as the one in the
        /// backup, which [`Existing::KeepBoth`] does not copy.
        kept: u64,
        /// Not restored. The warnings name them, as far as there is room.
        failed: u64,
        warnings: Vec<Warning>,
    },
    Failed {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Reason>,
        /// What a restore that ended early could not restore until then.
        #[serde(default)]
        warnings: Vec<Warning>,
    },
    /// The admin withdrew the command. Only the server writes this; an agent that is told so
    /// by the answer 409 says nothing.
    Cancelled,
    /// To [`Action::ListFolders`].
    Folders {
        /// At most [`MAX_KNOWN_FOLDERS`].
        folders: Vec<KnownFolder>,
        /// At most [`MAX_DRIVES`].
        drives: Vec<Drive>,
    },
    /// To [`Action::ListDisks`].
    Disks {
        /// At most [`crate::disk::MAX_DISKS`].
        disks: Vec<DiskInfo>,
    },
    /// To [`Action::Measure`]; without the speed, which only the server knows.
    Measured {
        answer: MeasureAnswer,
    },
    /// The end of an [`Action::Cover`], after its pages.
    Covered {
        /// Places that could not be looked at, as the pages name them as far as there was room.
        unreadable: u64,
        /// It was not looked through to the end.
        partial: bool,
    },
}

pub const MAX_KNOWN_FOLDERS: usize = 500;
pub const MAX_DRIVES: usize = 64;

/// `POST /agent/v1/commands/{id}/progress` while a restore runs, every few seconds. Counts what
/// the agent has done until now, in the sense of [`CommandResult::Restored`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreCount {
    pub files: u64,
    pub bytes: u64,
    pub kept: u64,
    pub failed: u64,
}

pub const MAX_BROWSE_ENTRIES: usize = 5000;

/// Answer to `GET /agent/v1/commands/{id}/image?page=<n>`: one page of the block list of the image
/// an open [`ImageRestoreOrder`] names. 404 once past the last page.
pub type ImagePageResponse = ImagePage;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowseEntry {
    pub path: String,
    pub name: String,
    pub is_folder: bool,
    pub size: Option<u64>,
}

/// `POST /agent/v1/runs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRun {
    pub job_id: i64,
    pub kind: BackupKind,
    pub trigger: Trigger,
    /// The run that broke off and is tried again with this one. Refused when the admin wanted it to
    /// end.
    #[serde(default)]
    pub after: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedRun {
    /// Also the id of the snapshot this run leaves behind.
    pub run_id: i64,
    /// `Full` when there was nothing to build upon, whatever was asked for.
    pub kind: BackupKind,
    /// The snapshot whose unchanged files need no reading.
    pub baseline: Option<i64>,
    /// A run of the same kind that broke off since the last snapshot: what it had read and is
    /// unchanged needs no reading either.
    pub resumes: Option<i64>,
    /// Shifts where files are cut into chunks. The same for every device of a server and unknown
    /// to whoever steals its disk: with public cutting rules the sizes of the chunk files would
    /// tell which known files are in the backups.
    pub chunk_seed: u64,
}

/// `POST /agent/v1/chunks/missing`, at most [`MAX_CHUNK_QUERY`] ids.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkQuery {
    pub run_id: i64,
    pub ids: Vec<ChunkId>,
}

pub const MAX_CHUNK_QUERY: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingChunks {
    pub ids: Vec<ChunkId>,
}

/// `POST /agent/v1/runs/{id}/entries`: the file list in pages, sorted by `compare_paths` across
/// all pages. Page numbers count up from 0; sending a page again with the same content is fine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryPage {
    pub page: u32,
    pub entries: Vec<Entry>,
}

/// Entries and total chunk references in one page. Whichever is reached first ends the page; a
/// single file with more chunks gets a page of its own.
pub const MAX_PAGE_ENTRIES: usize = 2000;
pub const MAX_PAGE_CHUNKS: usize = 20_000;
/// JSON bytes of one page. The agent ends a page long before, see [`TARGET_PAGE_BYTES`].
pub const MAX_PAGE_BYTES: usize = 64 * 1024 * 1024;
/// Paths and link targets are up to 32 KiB each, so a page also ends once they add up to this.
pub const TARGET_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// Chunks of one file, so its entry fits into a page: about 700 GB at about 1 MiB a chunk. A
/// larger file is skipped with a warning.
pub const MAX_FILE_CHUNKS: usize = 700_000;

/// Answer to `GET /agent/v1/commands/{id}/entries?page=<n>`: what the open order needs of the next
/// page that has any of it. And to `GET /agent/v1/runs/{id}/earlier/{run}?page=<n>`: the files of
/// this page, from the baseline or the run that broke off, whose chunks are all there. May be empty
/// although more pages follow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryPageResponse {
    /// The page the entries are from; their chunks are asked for with it.
    pub page: u32,
    pub entries: Vec<Entry>,
    pub next_page: Option<u32>,
}

/// `POST /agent/v1/runs/{id}/progress`, every few seconds; it also keeps the run alive. A run
/// without it for [`RUN_TIMEOUT_SECONDS`] has failed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub stats: RunStats,
    pub current_path: Option<String>,
    /// It waits for the end of a pause. Only to a server that [`AgentConfig::takes_pause`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// What the device counted ahead for a run that builds upon nothing. Only to a server that
    /// [`AgentConfig::takes_expected`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Counted>,
}

/// Files and their plain size, as [`crate::RunStats::files`] and `bytes` count them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counted {
    pub files: u64,
    pub bytes: u64,
}

/// A held run keeps deleted data on the server and the snapshot of the disk on the device, so after
/// this it ends with the reason `paused`, and the backup is made after the pause.
pub const MAX_HOLD_SECONDS: u64 = 2 * 60 * 60;

pub const RUN_TIMEOUT_SECONDS: u64 = 10 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressResponse {
    /// The admin wants the run to end: finish it as cancelled.
    pub cancel: bool,
}

/// `POST /agent/v1/runs/{id}/finish`. The server checks that every chunk and page is there
/// before the snapshot counts. Sending the same end again is fine.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishRun {
    pub state: RunState,
    pub pages: u32,
    pub stats: RunStats,
    pub warnings: Vec<Warning>,
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_flat_and_tagged() {
        let command = Command {
            id: 7,
            action: Action::RunJob {
                job_id: 3,
                kind: BackupKind::Differential,
            },
        };
        let json = serde_json::json!({
            "id": 7, "action": "run_job", "job_id": 3, "kind": "differential"
        });
        assert_eq!(serde_json::to_value(&command).unwrap(), json);
        assert_eq!(serde_json::from_value::<Command>(json).unwrap(), command);
        let restore = serde_json::json!({
            "id": 8, "action": "restore", "snapshot_id": 1, "paths": [],
            "target": { "type": "folder", "path": "/tmp/x" }, "existing": "keep",
            "platform": "linux", "same_device": true
        });
        let parsed: Command = serde_json::from_value(restore.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), restore);
    }

    #[test]
    fn an_older_agent_reads_every_order_that_does_not_ask_for_both() {
        let order = |existing, copy_suffix| {
            serde_json::to_value(RestoreOrder {
                snapshot_id: 1,
                paths: Vec::new(),
                target: RestoreTarget::Original,
                existing,
                platform: Platform::Linux,
                same_device: true,
                copy_suffix,
                no_links: false,
            })
            .unwrap()
        };
        // Not a field more than there was: an agent that denies unknown fields would refuse it.
        assert!(order(Existing::Keep, None).get("copy_suffix").is_none());
        let both = order(Existing::KeepBoth, Some("restored 2026-12-17".into()));
        assert_eq!(both["existing"], "keep_both");
        assert_eq!(both["copy_suffix"], "restored 2026-12-17");
        let parsed: RestoreOrder = serde_json::from_value(both).unwrap();
        assert_eq!(parsed.existing, Existing::KeepBoth);
        let result = serde_json::to_value(CommandResult::Cancelled).unwrap();
        assert_eq!(result, serde_json::json!({ "result": "cancelled" }));
    }

    #[test]
    fn a_restore_takes_what_was_chosen_and_the_folders_on_the_way() {
        let entry = |path: &str, kind| Entry {
            path: path.into(),
            kind,
            modified_ns: 0,
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
        };
        let folder = |path| entry(path, EntryKind::Directory);
        let link = |path| {
            let target = "x".into();
            entry(
                path,
                EntryKind::Symlink {
                    target,
                    folder: false,
                },
            )
        };
        let paths = ["/a/b".to_owned()];
        assert_eq!(select(&[], &folder("/x")), Some(Selection::Chosen));
        assert_eq!(select(&paths, &folder("/a/b")), Some(Selection::Chosen));
        assert_eq!(select(&paths, &link("/a/b/c")), Some(Selection::Chosen));
        assert_eq!(select(&paths, &folder("/a")), Some(Selection::OnTheWay));
        assert_eq!(select(&paths, &folder("/")), Some(Selection::OnTheWay));
        assert_eq!(select(&paths, &link("/a")), None);
        assert_eq!(select(&paths, &folder("/a/bc")), None);
    }

    #[test]
    fn the_agent_names_every_feature_it_has() {
        let named: Vec<_> = AGENT_FEATURES.split(',').collect();
        let all = [
            FEATURE_KEEP_BOTH,
            FEATURE_IMAGE,
            FEATURE_HOOKS,
            FEATURE_LIMITS,
            FEATURE_TRIAL,
            FEATURE_MOVED,
            FEATURE_NO_LINKS,
            FEATURE_FOLDERS,
            FEATURE_DRIVES,
            FEATURE_PAUSE,
            FEATURE_DISKS,
            FEATURE_MEASURE,
        ];
        assert_eq!(named, all);
    }

    #[test]
    fn an_image_restore_is_a_flat_command() {
        let command = Command {
            id: 9,
            action: Action::RestoreImage(ImageRestoreOrder {
                snapshot_id: 4,
                target: "/dev/sdb".into(),
                overwrite: true,
                disk: None,
            }),
        };
        let json = serde_json::json!({
            "id": 9, "action": "restore_image", "snapshot_id": 4, "target": "/dev/sdb",
            "overwrite": true
        });
        assert_eq!(serde_json::to_value(&command).unwrap(), json);
        assert_eq!(serde_json::from_value::<Command>(json).unwrap(), command);
    }

    #[test]
    fn a_token_never_shows_in_debug_output() {
        let response = EnrollResponse {
            device_id: 1,
            token: DeviceToken("geheim".into()),
        };
        assert!(!format!("{response:?}").contains("geheim"));
    }
}
