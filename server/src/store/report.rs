//! What a run reports about itself.

use hangar_backup_protocol::agent::Platform;
use hangar_backup_protocol::{
    reason, rest_below, Reason, Warning, MAX_MESSAGE_CHARS, MAX_PATH_BYTES, MAX_WARNINGS,
};
use serde::{Deserialize, Serialize};

/// How the codes about the program after a backup begin.
const AFTER_THE_BACKUP: &str = "hook_after_";

/// What a run could not read, and why it failed. Names files, so it is stored encrypted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub warnings: Vec<Warning>,
    pub message: Option<String>,
    /// Missing in reports of before there were any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

impl Report {
    /// The lengths are the device's, so they are cut here.
    pub fn new(
        mut warnings: Vec<Warning>,
        message: Option<String>,
        reason: Option<Reason>,
    ) -> Self {
        warnings.truncate(MAX_WARNINGS);
        for warning in &mut warnings {
            let end = warning.path.floor_char_boundary(MAX_PATH_BYTES);
            warning.path.truncate(end);
            warning.message = shortened(&warning.message);
            warning.reason = warning.reason.take().and_then(sound);
        }
        Self {
            warnings,
            message: message.as_deref().map(shortened),
            reason: reason.and_then(sound),
        }
    }
}

/// How many of the warnings mean that something is not in the backup.
pub fn missing(warnings: &[Warning]) -> u64 {
    warnings.iter().filter(|warning| is_gap(warning)).count() as u64
}

/// Whether something is not in the backup. A program after it or a file that changed takes nothing
/// from it, and without a reason nobody can tell. All others do, also one of an agent that is newer.
/// Of a link only the link is saved, an empty folder may be a drive that is not there, and a folder
/// with a reserved name is passed over with all that is in it.
fn is_gap(warning: &Warning) -> bool {
    warning.reason.as_ref().is_some_and(|reason| {
        !matches!(
            reason.code.as_str(),
            reason::FILE_CHANGED | reason::HOOKS_UNUSABLE
        ) && !reason.code.starts_with(AFTER_THE_BACKUP)
    })
}

/// Whether a whole path of the job is not in the backup: the reason says so, or something is missing
/// and the warning is about the path itself and not about something in it.
pub fn lacks_path(warnings: &[Warning], paths: &[String], platform: Platform) -> bool {
    let says_so = |warning: &Warning| {
        let reason = warning.reason.as_ref();
        reason.is_some_and(|reason| reason::WITHOUT_A_PATH.contains(&reason.code.as_str()))
    };
    let is_path = |warning: &Warning| {
        paths
            .iter()
            .any(|path| rest_below(&warning.path, path, platform).is_some_and(str::is_empty))
    };
    warnings
        .iter()
        .any(|warning| says_so(warning) || (is_gap(warning) && is_path(warning)))
}

/// The reason a device gave, when it looks like one. Its message says the same without it.
pub fn sound(reason: Reason) -> Option<Reason> {
    reason.is_valid().then(|| Reason {
        code: reason.code,
        detail: reason.detail.as_deref().map(shortened),
    })
}

pub fn shortened(message: &str) -> String {
    message.chars().take(MAX_MESSAGE_CHARS).collect()
}
