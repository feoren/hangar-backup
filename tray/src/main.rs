//! The icon beside the clock: the logo with a dot that says how the backups of this computer stand.
//! Green: everything is backed up. Yellow: a backup is missing. Red: the last one failed. Blue: one
//! is running. Gray: the agent does not run or has nothing to do. A click opens a window with the last
//! backups that also starts one; everything else is managed in the web interface. It reminds when
//! backups are missing, and `--versions <path>` opens the earlier versions of a file or folder there.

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
    match wanted(std::env::args_os().skip(1)) {
        Wanted::Versions(path) => {
            versions::show(path.as_ref());
            Ok(())
        }
        Wanted::Nothing => Ok(()),
        Wanted::Icon => icon::show(),
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[derive(Debug, PartialEq, Eq)]
enum Wanted {
    Icon,
    Versions(std::ffi::OsString),
    Nothing,
}

/// The switch takes one path and nothing else: the Explorer hands on whatever a name is.
#[cfg(any(windows, target_os = "macos"))]
fn wanted(mut args: impl Iterator<Item = std::ffi::OsString>) -> Wanted {
    match (args.next(), args.next(), args.next()) {
        (Some(option), Some(path), None) if option == "--versions" => Wanted::Versions(path),
        (Some(option), ..) if option == "--versions" => Wanted::Nothing,
        _ => Wanted::Icon,
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("the icon is built for Windows and macOS only so far")
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn the_switch_takes_one_path_and_nothing_else() {
        let read = |args: &[&str]| wanted(args.iter().map(std::ffi::OsString::from));
        assert_eq!(
            read(&["--versions", r"C:\a b"]),
            Wanted::Versions(r"C:\a b".into())
        );
        assert_eq!(
            read(&["--versions", "--versions"]),
            Wanted::Versions("--versions".into())
        );
        assert_eq!(read(&["--versions"]), Wanted::Nothing);
        assert_eq!(read(&["--versions", "a", "b"]), Wanted::Nothing);
        assert_eq!(read(&[]), Wanted::Icon);
        assert_eq!(read(&["other"]), Wanted::Icon);
    }
}
