//! Wire types of Hangar Backup: what the server and the agent say to each other ([`agent`]) and
//! what the web interface asks the server ([`admin`]). Types and checks only, no I/O. The routes
//! that carry them are listed in `docs/http-api.md`.

pub mod admin;
pub mod agent;
mod chunk;
pub mod copy;
pub mod disk;
pub mod ease;
mod entry;
mod hex;
pub mod image;
mod invite;
mod job;
pub mod measure;
pub mod passkey;
pub mod pattern;
pub mod people;
pub mod proof;
pub mod reason;
mod setup;
pub mod share;
mod text;
pub mod upkeep;
pub mod watch;

pub use chunk::{
    ChunkId, ChunkIdError, ChunkRef, MAX_CHUNK_BYTES, MIN_CHUNK_BYTES, TARGET_CHUNK_BYTES,
};
pub use entry::{
    compare_paths, fold_case, fold_letter, is_below, rest_below, validate_path, Entry, EntryKind,
    PathError, MAX_PATH_BYTES,
};
pub use invite::{validate_address, Fingerprint, Invite, InviteError};
pub use job::{
    is_hook_name, BackupKind, Hooks, ImageSettings, Job, JobError, JobSettings, Method, OnConnect,
    Reason, Retention, RunState, RunStats, Schedule, Trigger, Warning, MAX_MESSAGE_CHARS,
    MAX_WARNINGS,
};

pub use setup::{
    max_tag_bytes, read_tag, tag, Arch, Target, TargetError, MAX_TAG_INVITE_BYTES, TAG_MARK,
};

pub use text::is_invisible;

/// The version of server, agent and icon as it is shown: `X.Y.Z-Build` (`build.rs`).
pub const VERSION: &str = env!("HANGAR_BACKUP_VERSION");

/// Raised with every change an older peer cannot read. The agent sends it in the
/// `hangar-backup-protocol` header; the server answers 426 to another version.
pub const PROTOCOL_VERSION: u32 = 1;
pub const PROTOCOL_HEADER: &str = "hangar-backup-protocol";
