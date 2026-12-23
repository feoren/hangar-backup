//! The icon beside the clock: the logo with a dot that says how the backups of this computer stand.
//! Green: everything is backed up. Yellow: a backup is missing. Red: the last one failed. Blue: one
//! is running. Gray: the agent does not run or has nothing to do. A click opens a window with the last
//! backups that also starts one; everything else is managed in the web interface. It reminds when
//! backups are missing, and `--versions <file>` opens the earlier versions of a file there.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "macos"))]
mod desktop;
#[cfg(any(windows, target_os = "macos"))]
mod icon;
#[cfg(any(windows, target_os = "macos"))]
mod reminder;
#[cfg(any(windows, target_os = "macos"))]
mod texts;
#[cfg(any(windows, target_os = "macos"))]
mod versions;
#[cfg(any(windows, target_os = "macos"))]
mod window;

#[cfg(any(windows, target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(option), Some(file)) if option == "--versions" => {
            versions::show(file.as_ref());
            Ok(())
        }
        _ => icon::show(),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("the icon is built for Windows and macOS only so far")
}
