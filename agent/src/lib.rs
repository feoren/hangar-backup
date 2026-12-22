//! Hangar Backup agent: connects to the server, polls it for orders, backs up the device and restores it. The
//! binary is a thin shell around this library, so tests can drive it without environment
//! variables: the folder and every wait are parameters ([`Settings`], [`Timing`]).

mod access;
mod api;
mod ask;
mod backup;
mod browse;
mod changed;
mod connect;
mod control;
mod device;
// Built and tested, not yet part of a run: slice 2b of ADR 0005 uses it, and then this goes.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by a run from slice 2b of ADR 0005 on")
)]
mod disk;
mod earlier;
mod exclude;
mod fetch;
mod image;
mod image_restore;
mod log;
mod numbers;
mod page;
pub mod paths;
mod place;
mod read;
#[cfg(windows)]
mod real;
mod restore;
mod schedule;
mod service;
pub mod setup;
mod shadow;
mod shared;
mod status;
pub mod system;
#[cfg(feature = "test-hooks")]
pub mod testing;
mod timing;
mod upload;
mod walk;
mod within;

#[cfg(test)]
mod testutil;

use std::path::PathBuf;
use std::time::Duration;

use log::log;

pub use access::{default_dir, Access, AccessError, DIR_VARIABLE};
pub use api::ApiError;
pub use ask::{ask_for_backup, Asked};
pub use backup::RunError;
pub use connect::{connect, ConnectError, Connected};
pub use device::platform;
pub use service::{run, ServiceError};
pub use status::{read as read_status, read_journal, Entry, JobLine, Journal, Status};
pub use timing::Timing;

#[derive(Debug, Clone)]
pub struct Settings {
    /// Where the access file lives.
    pub dir: PathBuf,
    /// Where the icon beside the clock reads how the backups stand: the same folder, except for a
    /// service, whose own one is closed to users.
    pub status_dir: PathBuf,
    pub timing: Timing,
}

impl Settings {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            status_dir: dir.clone(),
            dir,
            timing: Timing::default(),
        }
    }
}

/// First thing in `main`: from now on no library is loaded from the folder of the program.
pub fn only_system_libraries() {
    #[cfg(windows)]
    real::only_system_libraries();
}

/// Runs the agent until somebody stops this program.
pub fn run_in_foreground(settings: &Settings) -> Result<(), ServiceError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run(settings, shutdown_signal()));
    // A thread stuck in a read of a dead drive must not keep the agent from ending.
    runtime.shutdown_timeout(Duration::from_secs(5));
    result
}

/// Ctrl+C everywhere, SIGTERM where there is one.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
