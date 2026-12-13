//! What the agent tells the server about its device when it connects.

use std::process::Command;

use hangar_backup_protocol::agent::Platform;

pub const fn platform() -> Platform {
    if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::Macos
    } else {
        Platform::Linux
    }
}

/// The computer's own name; a name given by the admin takes precedence.
pub fn host_name() -> String {
    let from_env = ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok());
    let name = from_env
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .or_else(|| run(&["hostname"]))
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    name.unwrap_or_else(|| "device".to_owned())
}

pub fn os_version() -> String {
    let text = match platform() {
        Platform::Windows => run(&["cmd", "/C", "ver"]),
        Platform::Macos => run(&["sw_vers", "-productVersion"]).map(|v| format!("macOS {v}")),
        Platform::Linux => std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find_map(|line| line.strip_prefix("PRETTY_NAME="))
                    .map(|name| name.trim_matches('"').to_owned())
            }),
    };
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

/// Runs a program (never through a shell) and returns what it printed.
fn run(argv: &[&str]) -> Option<String> {
    let output = Command::new(argv.first()?).args(&argv[1..]).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
