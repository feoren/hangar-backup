//! Paths of this device in the form the protocol writes them (`C:/Users/me`, `//nas/share/x`,
//! `/home/me`) and in the form the system wants them. On Windows the system form is the verbatim
//! one (`\\?\C:\...`), which has no limit of 260 characters.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use hangar_backup_protocol::{validate_path, PathError};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("the name cannot be written as text")]
    NotText,
    #[error("the path is not valid: {0}")]
    Invalid(#[from] PathError),
}

/// The system path for a protocol path, which must have passed `validate_path`.
pub fn to_system(path: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(windows_system(path))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(path)
    }
}

/// The protocol path for a system path.
pub fn to_protocol(path: &Path) -> Result<String, NameError> {
    let text = path.to_str().ok_or(NameError::NotText)?;
    let converted = if cfg!(windows) {
        windows_protocol(text)
    } else if text.len() > 1 {
        text.trim_end_matches('/').to_owned()
    } else {
        text.to_owned()
    };
    validate_path(&converted)?;
    Ok(converted)
}

/// A file name as text, when it has a form the protocol can carry.
pub fn name_text(name: &OsStr) -> Option<&str> {
    name.to_str()
}

/// The protocol path of `name` inside the folder `parent`.
pub fn join(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// The last part of a protocol path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `C:/a/b` becomes `\\?\C:\a\b`, `//nas/share/a` becomes `\\?\UNC\nas\share\a`. Anything else
/// (a path without drive) only changes its slashes.
pub fn windows_system(path: &str) -> String {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if drive {
        let rest = path[2..].replace('/', "\\");
        let rest = if rest.is_empty() { "\\".into() } else { rest };
        format!("\\\\?\\{}:{rest}", &path[..1])
    } else if let Some(share) = path.strip_prefix("//") {
        format!("\\\\?\\UNC\\{}", share.replace('/', "\\"))
    } else {
        path.replace('/', "\\")
    }
}

/// The reverse of [`windows_system`], for `C:\a`, `\\?\C:\a`, `\\nas\share\a` and
/// `\\?\UNC\nas\share\a`.
pub fn windows_protocol(text: &str) -> String {
    let slashes = text.replace('\\', "/");
    let plain = if let Some(rest) = slashes.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = slashes.strip_prefix("//?/") {
        rest.to_owned()
    } else {
        slashes
    };
    let trimmed = plain.trim_end_matches('/');
    match trimmed {
        "" => "/".to_owned(),
        // `C:` stands for the drive's root, there is no `C:/`.
        _ => trimmed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_become_verbatim() {
        assert_eq!(windows_system("C:"), "\\\\?\\C:\\");
        assert_eq!(
            windows_system("C:/Users/me/a b.txt"),
            "\\\\?\\C:\\Users\\me\\a b.txt"
        );
        assert_eq!(windows_system("//nas/share"), "\\\\?\\UNC\\nas\\share");
        assert_eq!(
            windows_system("//nas/share/x/y"),
            "\\\\?\\UNC\\nas\\share\\x\\y"
        );
        assert_eq!(windows_system("/rooted/x"), "\\rooted\\x");
    }

    #[test]
    fn windows_paths_come_back() {
        for (system, protocol) in [
            ("C:\\", "C:"),
            ("C:\\Users\\me", "C:/Users/me"),
            ("\\\\?\\C:\\Users\\me\\", "C:/Users/me"),
            ("\\\\?\\C:\\", "C:"),
            ("\\\\nas\\share\\a", "//nas/share/a"),
            ("\\\\?\\UNC\\nas\\share", "//nas/share"),
        ] {
            assert_eq!(windows_protocol(system), protocol, "{system}");
            assert_eq!(validate_path(protocol), Ok(()));
        }
        for protocol in ["C:", "C:/a/b", "//nas/share/a/b"] {
            assert_eq!(windows_protocol(&windows_system(protocol)), protocol);
        }
    }

    #[test]
    fn names_join_below_a_folder() {
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/home", "a b"), "/home/a b");
        assert_eq!(join("C:", "Users"), "C:/Users");
        assert_eq!(join("//nas/share", "x"), "//nas/share/x");
        assert_eq!(file_name("/home/me/a.txt"), "a.txt");
        assert_eq!(file_name("C:"), "C:");
    }

    #[cfg(unix)]
    #[test]
    fn unix_paths_stay_as_they_are() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(to_system("/home/me"), PathBuf::from("/home/me"));
        assert_eq!(
            to_protocol(Path::new("/home/me/")).as_deref(),
            Ok("/home/me")
        );
        assert_eq!(to_protocol(Path::new("/")).as_deref(), Ok("/"));
        let bad = Path::new(OsStr::from_bytes(b"/home/\xff"));
        assert_eq!(to_protocol(bad), Err(NameError::NotText));
        assert_eq!(name_text(bad.file_name().unwrap()), None);
        assert!(to_protocol(Path::new("relative")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_long_windows_path_is_usable() {
        let long = format!("C:/{}", vec!["a".repeat(50); 8].join("/"));
        let system = to_system(&long);
        assert!(system.to_string_lossy().starts_with("\\\\?\\C:\\"));
        assert_eq!(to_protocol(&system).as_deref(), Ok(long.as_str()));
    }
}
