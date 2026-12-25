//! What keeps the whole thing in order over the years: the emergency drill, news of the server's own
//! version, how computers are shown, and backups taken along. Below `/api/v1`.

use serde::{Deserialize, Serialize};

/// `GET /drill`: whether everything is at hand for the day it is needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrillStatus {
    /// 30 to 730; `None` for no reminder.
    pub every_days: Option<u16>,
    /// When the last one was finished.
    pub last_at: Option<i64>,
    /// When the next one is due; `None` without a reminder.
    pub due_at: Option<i64>,
    /// The steps done since the last finished one, at most 30 days old.
    pub done: Vec<DrillStep>,
    /// Those of `done` that somebody passed over.
    pub skipped: Vec<DrillStep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrillStep {
    /// The recovery key was typed in and is the right one: `POST /drill/key`.
    Key,
    /// The second copy is complete. The server looks itself.
    Copy,
    /// A file was brought back: a trial that went well, or a restore. The server looks itself.
    Restore,
    /// Somebody says that the boot stick starts.
    Stick,
    /// Somebody says that the emergency sheet is printed and up to date.
    Sheet,
}

/// `PUT /drill`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrillSettings {
    pub every_days: Option<u16>,
}

/// `POST /drill/steps`, answer [`DrillStatus`]: 409 `drill` for a step the server looks at itself
/// and does not find done, 422 for [`DrillStep::Key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrillDone {
    pub step: DrillStep,
    /// There is none, such as a second copy: it counts as looked at.
    #[serde(default)]
    pub skipped: bool,
}

/// `POST /drill/key`, answer [`DrillStatus`], 403 `wrong_key`. Without `Debug`, for the key.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrillKey {
    pub recovery_key: String,
}

/// `GET /server-update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerUpdate {
    /// Whether the server asks GitHub once a day. Off until the admin turns it on.
    pub looks: bool,
    /// Of the last look that ended, with an answer or an error. None while the first one is under way.
    pub checked_at: Option<i64>,
    /// The last look did not work.
    pub failed: bool,
    /// The version there is as N.N.N, only when it is newer than this server.
    pub newer: Option<String>,
    /// The build number of `newer`, to be shown as N.N.N-BUILD, when the release names it.
    pub build: Option<u32>,
}

/// `PUT /server-update`, answer [`ServerUpdate`]; turned on, it looks right away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerUpdateSettings {
    pub looks: bool,
}

pub const MAX_GROUP_CHARS: usize = 40;

/// `PUT /devices/{id}/look`: how the interface shows a computer, the same in every browser.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceLook {
    /// 1 to [`MAX_GROUP_CHARS`] characters, none invisible.
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub icon: DeviceIcon,
    #[serde(default)]
    pub color: DeviceColor,
    /// Smaller ones come first, those that are the same by their name.
    #[serde(default)]
    pub position: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceIcon {
    #[default]
    Computer,
    Laptop,
    Server,
    Home,
    Work,
    Game,
    Media,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceColor {
    #[default]
    None,
    Red,
    Orange,
    Green,
    Teal,
    Blue,
    Violet,
}

pub const MIN_EXPORT_PASSWORD_CHARS: usize = 10;

/// `POST /snapshots/{id}/exports`, answer [`ExportTicket`]: a backup, or a folder of it, as one
/// encrypted file to take along. The agent's program opens it without a server
/// (`open-export <file> <folder>`). Without `Debug`, for the password.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    /// `None` for everything.
    #[serde(default)]
    pub path: Option<String>,
    /// At least [`MIN_EXPORT_PASSWORD_CHARS`] characters.
    pub password: String,
    /// As for the ZIP, whose names and times it has.
    #[serde(default)]
    pub offset_minutes: i32,
}

/// `GET /exports/{ticket}` sends the file once, within a minute. Without `Debug`, for the ticket.
#[derive(Clone, Serialize, Deserialize)]
pub struct ExportTicket {
    pub ticket: String,
    pub name: String,
}
