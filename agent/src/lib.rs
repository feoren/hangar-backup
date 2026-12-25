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
mod connected;
mod control;
mod device;
// Only Windows reads a disk from more than one source.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
mod disk;
mod disks;
mod drives;
mod earlier;
mod fetch;
mod folders;
mod hidden;
mod hooks;
mod image;
mod image_restore;
mod log;
mod numbers;
mod open_export;
mod pace;
mod page;
pub mod paths;
mod pause;
mod place;
mod power;
mod read;
#[cfg(windows)]
mod real;
mod rescue;
mod restore;
mod running;
mod schedule;
mod service;
pub mod setup;
mod shadow;
mod shared;
mod status;
mod streak;
mod survey;
pub mod system;
mod templates;
#[cfg(feature = "test-hooks")]
pub mod testing;
mod timing;
mod trial;
mod update;
mod upkeep;
mod upload;
mod versions;
mod wake;
mod walk;
mod within;

#[cfg(test)]
mod testutil;

use std::path::PathBuf;
use std::time::Duration;

use log::log;

/// What threads stuck in a read still get once everything else is done.
const RUNTIME_GRACE: Duration = Duration::from_secs(5);

pub use access::{default_dir, Access, AccessError, DIR_VARIABLE};
pub use api::ApiError;
pub use ask::{ask_for_backup, ask_for_pause, Asked, PauseFor};
pub use backup::RunError;
pub use connect::{connect, ConnectError, Connected};
pub use device::platform;
pub use hidden::ask as ask_hidden;
pub use open_export::{open_export, OpenExportError};
pub use rescue::rescue;
pub use service::{run, run_for_system, ServiceError};
pub use status::{
    alive as agent_alive, read as read_status, read_journal, read_server, Entry, Held, JobLine,
    Journal, Link, Paused, Server, Status,
};
pub use streak::Streak;
pub use templates::{write as write_template, Template, TemplateError, Written};
pub use timing::Timing;
pub use update::PROBE_ARGUMENT as UPDATE_PROBE_ARGUMENT;
pub use versions::{address as versions_address, VersionsError};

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

/// Whether this program, about to take the installed one's place, is the version wanted and
/// reaches the server with the access in `dir`. Changes nothing.
pub fn update_probe(version: &str, dir: &std::path::Path) -> Result<(), String> {
    let own = update::base(hangar_backup_protocol::VERSION);
    if version != own {
        return Err(format!("this is version {own}"));
    }
    // Without the key it would be the last one that could ever be exchanged.
    if update::built_keys().is_empty() {
        return Err("it was built without the release key".into());
    }
    let (access, _) = Access::load_protected(dir).map_err(|error| error.to_string())?;
    let api = api::Api::new(&access.address, access.fingerprint, None, Timing::default())
        .map_err(|error| error.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime
        .block_on(api.health())
        .map_err(|error| error.to_string())
}

/// Runs the agent until somebody stops this program.
pub fn run_in_foreground(settings: &Settings) -> Result<(), ServiceError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run(settings, shutdown_signal()));
    // A thread stuck in a read of a dead drive must not keep the agent from ending.
    runtime.shutdown_timeout(RUNTIME_GRACE);
    result
}

/// As [`run_in_foreground`], for the service of systemd and launchd, see [`run_for_system`].
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn run_as_service(settings: &Settings) -> Result<(), ServiceError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(run_for_system(settings, shutdown_signal()));
    runtime.shutdown_timeout(RUNTIME_GRACE);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The service of Windows and launchd wait 60 seconds for the agent to end, see
    /// `system/windows.rs` and `system/macos.rs`.
    #[test]
    fn everything_waited_for_at_a_stop_fits_into_what_the_system_gives() {
        // The reading of a dead drive or a hook before the backup, the one after it, the last word
        // of the run, the note for the icon and the runtime.
        let timing = Timing::default();
        let longest = timing.final_limit
            + hooks::REAP
            + hooks::LAST_CHANCE
            + hooks::REAP
            + timing.final_limit
            + status::LAST_WORD
            + RUNTIME_GRACE;
        assert!(longest < Duration::from_secs(60), "{longest:?}");
    }
}
