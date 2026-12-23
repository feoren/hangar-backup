//! What a run reports about itself.

use hangar_backup_protocol::{Warning, MAX_MESSAGE_CHARS, MAX_PATH_BYTES, MAX_WARNINGS};
use serde::{Deserialize, Serialize};

/// What a run could not read, and why it failed. Names files, so it is stored encrypted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub warnings: Vec<Warning>,
    pub message: Option<String>,
}

impl Report {
    /// The lengths are the device's, so they are cut here.
    pub fn new(mut warnings: Vec<Warning>, message: Option<String>) -> Self {
        warnings.truncate(MAX_WARNINGS);
        for warning in &mut warnings {
            let end = warning.path.floor_char_boundary(MAX_PATH_BYTES);
            warning.path.truncate(end);
            warning.message = shortened(&warning.message);
        }
        Self {
            warnings,
            message: message.as_deref().map(shortened),
        }
    }
}

pub fn shortened(message: &str) -> String {
    message.chars().take(MAX_MESSAGE_CHARS).collect()
}
