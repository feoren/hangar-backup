//! What lies in folders of a device right now: how much a backup of them would take, and whether all
//! of it is backed up. The device is asked while somebody waits; the answers are for `/api/v1`.

use serde::{Deserialize, Serialize};

/// Groups of patterns of one [`MeasureRequest`].
pub const MAX_MEASURE_GROUPS: usize = 20;
/// How long the device looks before it answers with what it has until then.
pub const MEASURE_SECONDS: u64 = 60;
/// Files a [`CoverAnswer`] names at most.
pub const MAX_UNCOVERED: usize = 200;

/// `POST /devices/{id}/measure`: counts what a job with these paths would take, without reading a
/// file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasureRequest {
    /// As in the job settings.
    pub paths: Vec<String>,
    pub excludes: Vec<String>,
    /// Patterns that are not left out yet: the answer says for each group what it would save. At
    /// most [`MAX_MEASURE_GROUPS`].
    #[serde(default)]
    pub groups: Vec<PatternGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatternGroup {
    /// Whatever the asker calls it: 1 to 40 letters, digits, `-` and `_`.
    pub id: String,
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasureAnswer {
    /// What would be backed up, with every group still in it.
    pub files: u64,
    pub bytes: u64,
    /// Folders that could not be looked into.
    pub unreadable: u64,
    /// It took longer than [`MEASURE_SECONDS`]: all numbers are at least so large.
    pub partial: bool,
    /// In the order asked for.
    pub groups: Vec<GroupSize>,
    /// How fast this device sent new data in its last backups; `None` without one that says enough.
    pub bytes_per_second: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSize {
    pub id: String,
    pub files: u64,
    pub bytes: u64,
}

/// `POST /devices/{id}/cover`: whether everything in a folder, or a file, is in the newest backups
/// of the device just as it is there now, by its size and time of change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverRequest {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverAnswer {
    /// Files and links there now, and the size of the files.
    pub files: u64,
    pub bytes: u64,
    /// Of them in the newest backup of a job as they are.
    pub covered: u64,
    /// Folders and files that could not be looked at.
    pub unreadable: u64,
    /// The device or a list could not be looked through to the end. Then nobody may say that all is
    /// backed up.
    pub partial: bool,
    /// The first [`MAX_UNCOVERED`] that are not.
    pub uncovered: Vec<Uncovered>,
    /// The backups that have the covered ones, newest first. Each should be kept
    /// ([`crate::watch::KeepRequest`]) before the files are deleted, or its rule deletes them later.
    pub snapshots: Vec<CoveringSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uncovered {
    pub path: String,
    pub size: u64,
    pub why: UncoveredWhy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UncoveredWhy {
    /// In no newest backup.
    Missing,
    /// There with another size or time.
    Changed,
    /// It could not be read at the device.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoveringSnapshot {
    pub snapshot_id: i64,
    pub job_id: i64,
    pub job_name: String,
    pub backed_up_at: i64,
    /// It has a label already and is not deleted by a rule.
    pub kept: bool,
    /// The check found damage in it: it proves nothing, and its files count as missing.
    pub damaged: bool,
}
