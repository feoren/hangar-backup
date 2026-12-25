//! Folders that nobody else can change.

use std::path::Path;

/// For the folder of an agent, which starts only where others can change nothing.
pub fn close_to_others(folder: &Path) {
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap(),
        std::env::var("USERNAME").unwrap()
    );
    let closed = std::process::Command::new("icacls")
        .arg(folder)
        .args(["/inheritance:r", "/grant:r"])
        .args(["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])
        .arg(format!("{user}:(OI)(CI)F"))
        .output()
        .unwrap();
    assert!(closed.status.success());
}
