//! launchd: a daemon for the agent, and the icon for everybody who signs in.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::unix::{call, make_folder, must, remove, write_public};
use crate::{AccessError, ApiError, ServiceError};

use super::{Layout, SystemError};

pub use super::unix::{check_admin, own};

const STOP_LIMIT: Duration = Duration::from_secs(60);
const LAUNCHCTL: &str = "/bin/launchctl";
const DAEMON: &str = "com.feoren.hangar-backup.agent";
const DAEMON_FILE: &str = "/Library/LaunchDaemons/com.feoren.hangar-backup.agent.plist";
const ICON: &str = "com.feoren.hangar-backup.tray";
const ICON_FILE: &str = "/Library/LaunchAgents/com.feoren.hangar-backup.tray.plist";
/// What makes launchd start the agent and the icon.
pub const SERVICE_FILES: [&str; 2] = [DAEMON_FILE, ICON_FILE];

pub fn layout() -> Result<Layout, SystemError> {
    let base = PathBuf::from("/Library/Application Support/Hangar Backup");
    Ok(Layout {
        agent: base.join("hangar-backup-agent"),
        tray: Some(base.join("hangar-backup-tray")),
        data: base.join("data"),
        status: base.join("status"),
        base,
    })
}

/// `options`: further keys as XML.
fn plist(label: &str, program: &Path, args: &[&str], options: &str) -> String {
    let program = program.display().to_string();
    let argv: String = std::iter::once(program.as_str())
        .chain(args.iter().copied())
        .map(|arg| format!("    <string>{arg}</string>\n"))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{label}</string>\n  \
         <key>ProgramArguments</key>\n  <array>\n{argv}  </array>\n  \
         <key>RunAtLoad</key>\n  <true/>\n{options}</dict>\n</plist>\n"
    )
}

/// What launchd says about the daemon; `None` when it does not know it.
fn state() -> Result<Option<String>, SystemError> {
    let target = format!("system/{DAEMON}");
    let output = std::process::Command::new(LAUNCHCTL)
        .args(["print", &target])
        .output()
        .map_err(super::failed(LAUNCHCTL))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(output.status.success().then_some(text))
}

/// Loaded is also one that has ended and is started again later.
fn is_running(state: &str) -> bool {
    state.lines().any(|line| line.trim() == "state = running")
}

pub fn stop() -> Result<(), SystemError> {
    if state()?.is_none() {
        return Ok(());
    }
    must(&[LAUNCHCTL, "bootout", &format!("system/{DAEMON}")])?;
    // It may come back before the agent has ended.
    let begin = Instant::now();
    while state()?.is_some() {
        if begin.elapsed() > STOP_LIMIT {
            return Err(SystemError::System("the service does not stop".into()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

pub fn make_folders(layout: &Layout) -> Result<(), SystemError> {
    make_folder(&layout.base, 0o755)?;
    make_folder(&layout.status, 0o755)?;
    make_folder(&layout.data, 0o700)?;
    make_folder(&layout.data.join(crate::hooks::FOLDER), 0o700)
}

pub fn register(layout: &Layout) -> Result<(), SystemError> {
    // Again after a failure, not when the server has removed the device.
    let options =
        "  <key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  \
                   </dict>\n  <key>ThrottleInterval</key>\n  <integer>60</integer>\n  \
                   <key>ExitTimeOut</key>\n  <integer>60</integer>\n";
    let agent = plist(DAEMON, &layout.agent, &["service"], options);
    write_public(DAEMON_FILE.as_ref(), &agent)?;
    if let Some(tray) = layout.tray.as_ref().filter(|tray| tray.exists()) {
        write_public(ICON_FILE.as_ref(), &plist(ICON, tray, &[], ""))?;
    }
    Ok(())
}

/// It comes with the next sign-in.
#[allow(clippy::unnecessary_wraps)]
pub fn show_icon(_layout: &Layout) -> std::io::Result<()> {
    Ok(())
}

pub fn start(layout: &Layout) -> Result<(), SystemError> {
    must(&[LAUNCHCTL, "bootstrap", "system", DAEMON_FILE])?;
    std::thread::sleep(Duration::from_secs(2));
    match state()?.is_some_and(|state| is_running(&state)) {
        true => Ok(()),
        false => Err(SystemError::NotRunning(layout.log().display().to_string())),
    }
}

/// `false` when there was no service.
pub fn unregister() -> Result<bool, SystemError> {
    let installed = remove(DAEMON_FILE.as_ref())?;
    remove(ICON_FILE.as_ref())?;
    // The running icon goes with the next sign-out.
    let _ = call(&[LAUNCHCTL, "remove", ICON]);
    Ok(installed)
}

pub fn serve(layout: &Layout) -> Result<(), SystemError> {
    crate::log::to_file(&layout.log());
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
    fn the_plist_names_program_and_arguments() {
        let text = plist("label", Path::new("/a b/agent"), &["service"], "");
        assert!(text.contains("<string>/a b/agent</string>\n    <string>service</string>"));
        assert_eq!(
            text.matches("<dict>").count(),
            text.matches("</dict>").count()
        );
    }

    #[test]
    fn a_daemon_that_waits_for_its_next_start_does_not_run() {
        assert!(is_running("system/x = {\n\tstate = running\n\tpid = 7\n}"));
        assert!(!is_running("system/x = {\n\tstate = not running\n}"));
        assert!(!is_running("system/x = {\n\tstate = spawn scheduled\n}"));
    }
}
