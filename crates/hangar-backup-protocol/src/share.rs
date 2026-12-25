//! A link to one file or folder of a backup, for somebody without an account. The token in it is the only
//! secret; it is sent in a body and never in an address, which would stand in logs.

use serde::{Deserialize, Serialize};

/// A share is valid for 1 to this many hours.
pub const MAX_SHARE_HOURS: u32 = 720;
/// 1 to this many downloads, when they are limited at all.
pub const MAX_SHARE_DOWNLOADS: u32 = 100;
/// So many can be open at once.
pub const MAX_SHARES: u32 = 100;

/// `POST /snapshots/{id}/shares`. Without `Debug`, for the password.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareRequest {
    /// Of an ordinary file or a folder, which is handed out as a ZIP.
    pub path: String,
    /// 1 to [`MAX_SHARE_HOURS`].
    pub valid_hours: u32,
    /// 1 to [`MAX_SHARE_DOWNLOADS`]; `None` for as often as somebody likes.
    #[serde(default)]
    pub max_downloads: Option<u32>,
    /// Asked for beside the link: 6 to 200 characters. The server keeps an Argon2id hash.
    #[serde(default)]
    pub password: Option<String>,
}

/// Answer to it. Without `Debug`, for the token.
#[derive(Clone, Serialize, Deserialize)]
pub struct NewShare {
    pub id: i64,
    /// 256 random bits in base64url. Told only here: the server keeps a hash.
    pub token: String,
    pub expires_ms: i64,
}

/// One of the answer to `GET /shares`, newest first: only those that still open something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub id: i64,
    pub snapshot_id: i64,
    pub device_name: String,
    pub job_name: String,
    pub path: String,
    /// Of a folder the size of its files, before they are packed.
    pub size: u64,
    pub folder: bool,
    pub has_password: bool,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub downloads: u32,
    pub max_downloads: Option<u32>,
}

/// `POST /share` as JSON and `POST /share/download` as a form. Without `Debug`, for the token.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareTokenRequest {
    pub token: String,
    /// 403 `share_password` when one is needed and this is missing or wrong; so many wrong ones end
    /// the link: [`MAX_SHARE_GUESSES`].
    #[serde(default)]
    pub password: Option<String>,
}

pub const MAX_SHARE_GUESSES: u32 = 20;

/// Answer to `POST /share`: all that a stranger learns, and only with the password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFile {
    /// Without the folders it was in.
    pub name: String,
    pub size: u64,
    /// It comes as a ZIP.
    pub folder: bool,
    pub expires_ms: i64,
    /// `None` for as often as somebody likes.
    pub downloads_left: Option<u32>,
}
