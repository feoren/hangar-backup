//! What Linux and macOS share.

use std::fs;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use std::process::Command;

use super::{failed, SystemError};

pub fn check_admin() -> Result<(), SystemError> {
    match rustix::process::geteuid().is_root() {
        true => Ok(()),
        false => Err(SystemError::NotAdmin),
    }
}

/// A folder of root's with these permissions, whatever it had before.
pub fn make_folder(path: &Path, mode: u32) -> Result<(), SystemError> {
    let make = || {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(mode).create(path)?;
        // Not through a link in its place.
        let folder = fs::File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(path)?;
        std::os::unix::fs::fchown(&folder, Some(0), Some(0))?;
        folder.set_permissions(fs::Permissions::from_mode(mode))
    };
    make().map_err(failed(path.display().to_string()))
}

/// Everybody may start a program, and only root may change it.
pub fn own(program: &fs::File) -> std::io::Result<()> {
    if rustix::process::geteuid().is_root() {
        std::os::unix::fs::fchown(program, Some(0), Some(0))?;
    }
    program.set_permissions(fs::Permissions::from_mode(0o755))
}

/// Complete or as it was before, and readable for everybody: such files hold no secrets.
pub fn write_public(path: &Path, text: &str) -> Result<(), SystemError> {
    let write = || {
        let new = path.with_added_extension("new");
        fs::write(&new, text)?;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o644))?;
        fs::File::open(&new)?.sync_all()?;
        fs::rename(&new, path)
    };
    write().map_err(failed(path.display().to_string()))
}

/// `false` when there was none.
pub fn remove(path: &Path) -> Result<bool, SystemError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(failed(path.display().to_string())(error)),
    }
}

/// Runs a program of the system, by its full path. What it says goes to the terminal.
pub fn call(argv: &[&str]) -> Result<bool, SystemError> {
    let [program, args @ ..] = argv else {
        return Ok(false);
    };
    let status = Command::new(program).args(args).status();
    Ok(status.map_err(failed(*program))?.success())
}

/// As [`call`], and it has to succeed.
pub fn must(argv: &[&str]) -> Result<(), SystemError> {
    match call(argv)? {
        true => Ok(()),
        false => Err(SystemError::System(format!("{} failed", argv.join(" ")))),
    }
}
