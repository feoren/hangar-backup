//! Hangar Backup agent: connects to the server, polls it for orders, backs up the device and restores it. The
//! binary is a thin shell around this library, so tests can drive it without environment
//! variables: the folder and every wait are parameters ([`Settings`], [`Timing`]).

mod access;
mod api;
mod backup;
mod browse;
mod changed;
mod connect;
mod control;
mod device;
mod earlier;
mod exclude;
mod fetch;
mod page;
pub mod paths;
mod place;
mod read;
mod restore;
mod schedule;
mod service;
mod shared;
mod status;
mod timing;
mod upload;
mod walk;

#[cfg(test)]
mod testutil;

use std::path::PathBuf;

pub use access::{default_dir, Access, AccessError, DIR_VARIABLE};
pub use api::ApiError;
pub use backup::RunError;
pub use connect::{connect, ConnectError, Connected};
pub use device::platform;
pub use service::{run, ServiceError};
pub use status::{read as read_status, Status};
pub use timing::Timing;

#[derive(Debug, Clone)]
pub struct Settings {
    /// Where the access file lives.
    pub dir: PathBuf,
    pub timing: Timing,
}

impl Settings {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            timing: Timing::default(),
        }
    }
}

/// One line on stderr; the service manager adds time and keeps the log.
fn log(line: String) {
    eprintln!("hangar-backup-agent: {line}");
}
