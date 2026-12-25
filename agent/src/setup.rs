//! The invite appended to the program (ADR 0004): how the agent finds it and keeps it off the disk.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};

use hangar_backup_protocol::{max_tag_bytes, read_tag};

use crate::system::SystemError;
use crate::{ApiError, ConnectError};

pub mod texts;

use texts::{fill, Texts};

/// The argument with which the installer starts itself elevated. It never elevates again.
pub const ELEVATED_ARGUMENT: &str = "elevated-setup";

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

/// An answer to [`Texts::question`]. The English one counts in every language.
pub fn confirmed(answer: &str, texts: &Texts) -> bool {
    let answer = answer.trim().to_lowercase();
    ["y", "yes"].contains(&answer.as_str()) || texts.yes.contains(&answer.as_str())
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

/// What went wrong, in the language of the user. The rare rest stays in English behind a sentence
/// that is not: it is for whoever is asked for help.
pub fn told(error: &SystemError, texts: &Texts) -> String {
    match error {
        SystemError::NotAdmin | SystemError::ElevationDeclined => texts.declined.into(),
        SystemError::Removed => texts.removed.into(),
        SystemError::NotRunning(log) => fill(texts.not_running, "log", log),
        SystemError::Connect(ConnectError::Refused) => texts.refused.into(),
        SystemError::Connect(ConnectError::Invite(_)) => texts.bad_invite.into(),
        SystemError::Connect(ConnectError::Api(ApiError::Network(_) | ApiError::Timeout)) => {
            format!("{}\n({error})", texts.unreachable)
        }
        _ => format!("{} {error}", texts.failed),
    }
}

/// What the user can do about a failure of the installer. It holds an invite of its own, so it can
/// connect the computer as a new device.
pub fn next_step(error: &SystemError, texts: &Texts) -> Option<&'static str> {
    match error {
        SystemError::Connect(ConnectError::Refused | ConnectError::Invite(_)) => {
            Some(texts.download_again)
        }
        SystemError::NotAdmin | SystemError::ElevationDeclined => Some(texts.double_click_again),
        SystemError::Removed => Some(texts.connect_again),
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
        let texts = texts::of("de");
        assert_eq!(next_step(&refused, texts), Some(texts.double_click_again));
    }

    #[test]
    fn the_answers_are_read_strictly() {
        for yes in ["y", "Y", " yes\r\n"] {
            assert!(confirmed(yes, texts::of("en")), "{yes:?}");
            assert!(confirmed(yes, texts::of("ru")), "{yes:?}");
        }
        for no in ["", "\n", "n", "ja", "yy"] {
            assert!(!confirmed(no, texts::of("en")), "{no:?}");
        }
        for (language, yes) in [("de", "J\r\n"), ("ru", "Д"), ("es", "Sí"), ("tr", "E")] {
            assert!(confirmed(yes, texts::of(language)), "{yes:?}");
        }
        assert!(!confirmed("n", texts::of("de")));
        assert_eq!(existing("r\r\n"), Existing::Replace);
        assert_eq!(existing(" R "), Existing::Replace);
        for keep in ["", "\n", "x", "replace"] {
            assert_eq!(existing(keep), Existing::Keep, "{keep:?}");
        }
    }

    #[test]
    fn a_refused_invite_says_what_to_do() {
        let texts = texts::of("de");
        let refused = SystemError::Connect(ConnectError::Refused);
        assert_eq!(told(&refused, texts), texts.refused);
        assert_eq!(next_step(&refused, texts), Some(texts.download_again));
        assert_eq!(next_step(&SystemError::NoInvite, texts), None);
    }

    #[test]
    fn a_failure_keeps_what_helps_to_find_its_cause() {
        let texts = texts::of("de");
        let away = SystemError::Connect(ConnectError::Api(ApiError::Network("refused".into())));
        let told_away = told(&away, texts);
        assert!(told_away.starts_with(texts.unreachable) && told_away.contains("refused"));
        let rare = told(&SystemError::System("code 5".into()), texts);
        assert_eq!(rare, format!("{} code 5", texts.failed));
        let log = told(&SystemError::NotRunning("agent.log".into()), texts);
        assert!(log.ends_with("agent.log"), "{log}");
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
