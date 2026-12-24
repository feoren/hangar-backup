//! systemd.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::unix::{call, make_folder, must, remove, write_public};
use crate::{AccessError, ApiError, ServiceError};

use super::{Layout, SystemError};

pub use super::unix::own;

const UNIT: &str = "hangar-backup-agent.service";
const UNIT_FILE: &str = "/etc/systemd/system/hangar-backup-agent.service";
/// What makes systemd start the agent, and what could change how.
pub const SERVICE_FILES: [&str; 2] = [
    UNIT_FILE,
    "/etc/systemd/system/multi-user.target.wants/hangar-backup-agent.service",
];
pub const DROP_INS: &str = "/etc/systemd/system/hangar-backup-agent.service.d";

pub fn layout() -> Result<Layout, SystemError> {
    let data = PathBuf::from("/var/lib/hangar-backup-agent");
    Ok(Layout {
        base: data.clone(),
        agent: "/usr/local/bin/hangar-backup-agent".into(),
        // There is no icon on Linux yet.
        tray: None,
        status: data.clone(),
        data,
    })
}

/// Also whether there is a systemd at all: that has to be known before an invite is used up.
pub fn check_admin() -> Result<(), SystemError> {
    super::unix::check_admin()?;
    systemctl().map(drop)
}

fn systemctl() -> Result<&'static str, SystemError> {
    let known = ["/usr/bin/systemctl", "/bin/systemctl"];
    let found = known.into_iter().find(|path| Path::new(path).exists());
    let running = Path::new("/run/systemd/system").exists();
    found.filter(|_| running).ok_or_else(|| {
        SystemError::System(
            "this system does not use systemd; start `hangar-backup-agent run` with its own means"
                .into(),
        )
    })
}

fn unit(program: &Path) -> String {
    format!(
        "# Written by `hangar-backup-agent install`.\n\
         [Unit]\n\
         Description=Hangar Backup agent\n\
         Documentation=https://github.com/feoren/hangar-backup\n\
         Wants=network-online.target\n\
         After=network-online.target\n\
         \n\
         [Service]\n\
         ExecStart={} service\n\
         Restart=on-failure\n\
         RestartSec=60\n\
         UMask=0077\n\
         # It reads every file and writes restored ones, so it needs the rights of root, but these not.\n\
         # No option here may hide a folder: it would be missing in the backups. ProtectKernelModules\n\
         # does that.\n\
         CapabilityBoundingSet=~CAP_SYS_MODULE CAP_SYS_BOOT CAP_SYS_TIME\n\
         NoNewPrivileges=yes\n\
         ProtectKernelTunables=yes\n\
         ProtectControlGroups=yes\n\
         # Not ProtectClock: it also takes the right to wake the computer. The clock itself is\n\
         # protected by CAP_SYS_TIME above.\n\
         RestrictRealtime=yes\n\
         LockPersonality=yes\n\
         \n\
         [Install]\n\
         WantedBy=multi-user.target\n",
        program.display()
    )
}

pub fn stop() -> Result<(), SystemError> {
    let systemctl = systemctl()?;
    if Path::new(UNIT_FILE).exists() {
        must(&[systemctl, "stop", UNIT])?;
    }
    Ok(())
}

pub fn make_folders(layout: &Layout) -> Result<(), SystemError> {
    make_folder(&layout.data, 0o700)?;
    make_folder(&layout.data.join(crate::hooks::FOLDER), 0o700)
}

pub fn register(layout: &Layout) -> Result<(), SystemError> {
    write_public(UNIT_FILE.as_ref(), &unit(&layout.agent))?;
    must(&[systemctl()?, "daemon-reload"])?;
    must(&[systemctl()?, "enable", "--quiet", UNIT])
}

/// There is none.
#[allow(clippy::unnecessary_wraps)]
pub fn show_icon(_layout: &Layout) -> std::io::Result<()> {
    Ok(())
}

pub fn start(_layout: &Layout) -> Result<(), SystemError> {
    let systemctl = systemctl()?;
    must(&[systemctl, "start", UNIT])?;
    // A service that ends at once has started all the same.
    std::thread::sleep(Duration::from_secs(2));
    match call(&[systemctl, "is-active", "--quiet", UNIT])? {
        true => Ok(()),
        false => Err(SystemError::NotRunning(format!("journalctl -u {UNIT}"))),
    }
}

/// `false` when there was no service.
pub fn unregister() -> Result<bool, SystemError> {
    let systemctl = systemctl()?;
    let installed = Path::new(UNIT_FILE).exists();
    if installed {
        // The unit goes even when disabling fails, as after an installation that could not enable
        // it; the failure is still told.
        let disabled = must(&[systemctl, "disable", "--quiet", UNIT]);
        remove(UNIT_FILE.as_ref())?;
        must(&[systemctl, "daemon-reload"])?;
        disabled?;
    }
    Ok(installed)
}

/// The journal keeps what goes to stderr.
pub fn serve(layout: &Layout) -> Result<(), SystemError> {
    match crate::run_in_foreground(&layout.settings()) {
        // Nothing gets better by starting again.
        Err(ServiceError::Api(ApiError::Removed)) => {
            crate::log(ApiError::Removed.to_string());
            Ok(())
        }
        // Installed by a package and not yet connected: `install <invite>` starts it.
        Err(ServiceError::Access(AccessError::Missing)) => {
            crate::log(AccessError::Missing.to_string());
            Ok(())
        }
        ended => ended.map_err(|error| SystemError::System(error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_starts_the_installed_program_again_after_a_failure() {
        let text = unit(Path::new("/usr/local/bin/hangar-backup-agent"));
        assert!(text.contains("\nExecStart=/usr/local/bin/hangar-backup-agent service\n"));
        assert!(text.contains("\nRestart=on-failure\n"));
        // Waking needs CAP_WAKE_ALARM, which these would take.
        assert!(!text.contains("\nProtectClock="));
        assert!(!text.contains("CAP_WAKE_ALARM"));
        // An empty folder in the place of `/usr/lib/modules` would look like a complete backup.
        for hides in [
            "ProtectKernelModules=",
            "ProtectSystem=",
            "ProtectHome=",
            "PrivateTmp=",
        ] {
            assert!(!text.contains(&format!("\n{hides}")), "{hides}");
        }
        assert!(text.lines().all(|line| !line.starts_with(' ')));
    }
}
