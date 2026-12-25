//! The invite appended to the program (ADR 0004): how the agent finds it and keeps it off the disk.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};

use hangar_backup_protocol::{max_tag_bytes, read_tag};

use crate::system::SystemError;
use crate::ConnectError;

/// The argument with which the installer starts itself elevated. It never elevates again.
pub const ELEVATED_ARGUMENT: &str = "elevated-setup";
pub const NEW_INSTALLER: &str = "Download a new installer in the web interface.";
pub const DOUBLE_CLICK_AGAIN: &str =
    "Double-click the file again and allow the administrator rights.";

/// What the installer does at its start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Start itself again with administrator rights.
    Elevate,
    /// Install in this process.
    Install,
}

/// `marked`: this process was started by an installer that elevated it. That one never elevates
/// again, so a refusal of Windows cannot make a loop.
pub fn step(elevated: bool, marked: bool) -> Result<Step, SystemError> {
    match (elevated, marked) {
        (true, _) => Ok(Step::Install),
        (false, false) => Ok(Step::Elevate),
        (false, true) => Err(SystemError::ElevationDeclined),
    }
}

/// An answer to "Continue? [y/N]".
pub fn confirmed(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What to do with a connection that is there already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    /// Connect again with the invite, as a new device.
    Replace,
    /// Keep the connection and only install.
    Keep,
}

pub fn existing(answer: &str) -> Existing {
    match answer.trim().eq_ignore_ascii_case("r") {
        true => Existing::Replace,
        false => Existing::Keep,
    }
}

/// The installer holds an invite of its own, so it can connect the computer as a new device.
const CONNECT_AGAIN: &str = "Double-click the installer again and answer R to connect it anew.";

/// What the user can do about a failure of the installer.
pub fn next_step(error: &SystemError) -> Option<&'static str> {
    match error {
        SystemError::Connect(ConnectError::Refused | ConnectError::Invite(_)) => {
            Some(NEW_INSTALLER)
        }
        SystemError::NotAdmin | SystemError::ElevationDeclined => Some(DOUBLE_CLICK_AGAIN),
        SystemError::Removed => Some(CONNECT_AGAIN),
        _ => None,
    }
}

/// The tag at the end of a file: the invite and how many bytes the tag takes. The position of the
/// file is not kept.
pub fn tag_of(file: &mut File) -> io::Result<Option<(String, usize)>> {
    let length = file.metadata()?.len();
    let wanted = u64::try_from(max_tag_bytes())
        .unwrap_or(u64::MAX)
        .min(length);
    file.seek(SeekFrom::End(
        -i64::try_from(wanted).map_err(io::Error::other)?,
    ))?;
    let mut end = Vec::new();
    file.take(wanted).read_to_end(&mut end)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(read_tag(&end))
}

/// The invite behind this program's last byte, if the server put one there.
#[cfg(windows)]
pub fn own_invite() -> io::Result<Option<String>> {
    let mut own = File::open(std::env::current_exe()?)?;
    Ok(tag_of(&mut own)?.map(|(invite, _)| invite))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use hangar_backup_protocol::tag;

    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn the_elevated_one_never_elevates_again() {
        assert_eq!(step(false, false).unwrap(), Step::Elevate);
        assert_eq!(step(true, false).unwrap(), Step::Install);
        assert_eq!(step(true, true).unwrap(), Step::Install);
        let refused = step(false, true).unwrap_err();
        assert!(matches!(refused, SystemError::ElevationDeclined));
        assert_eq!(next_step(&refused), Some(DOUBLE_CLICK_AGAIN));
    }

    #[test]
    fn the_answers_are_read_strictly() {
        for yes in ["y", "Y", " yes\r\n"] {
            assert!(confirmed(yes), "{yes:?}");
        }
        for no in ["", "\n", "n", "ja", "yy"] {
            assert!(!confirmed(no), "{no:?}");
        }
        assert_eq!(existing("r\r\n"), Existing::Replace);
        assert_eq!(existing(" R "), Existing::Replace);
        for keep in ["", "\n", "x", "replace"] {
            assert_eq!(existing(keep), Existing::Keep, "{keep:?}");
        }
    }

    #[test]
    fn a_refused_invite_says_what_to_do() {
        let refused = SystemError::Connect(ConnectError::Refused);
        assert_eq!(next_step(&refused), Some(NEW_INSTALLER));
        assert_eq!(next_step(&SystemError::NoInvite), None);
    }

    #[test]
    fn the_tag_is_read_from_the_end_of_a_file() {
        let dir = TempDir::new("setup-tag");
        let path = dir.path().join("program");
        let mut content = vec![7u8; 5000];
        fs::write(&path, &content).unwrap();
        assert_eq!(tag_of(&mut File::open(&path).unwrap()).unwrap(), None);
        let invite = "https://nas.local:8480/invite#abc.0123";
        let tag = tag(invite).unwrap();
        content.extend(&tag);
        fs::write(&path, &content).unwrap();
        let found = tag_of(&mut File::open(&path).unwrap()).unwrap();
        assert_eq!(found, Some((invite.to_owned(), tag.len())));
        // A file shorter than the tag's largest size.
        fs::write(&path, &tag).unwrap();
        let found = tag_of(&mut File::open(&path).unwrap()).unwrap();
        assert_eq!(found, Some((invite.to_owned(), tag.len())));
        fs::write(&path, b"").unwrap();
        assert_eq!(tag_of(&mut File::open(&path).unwrap()).unwrap(), None);
    }
}
