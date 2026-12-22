//! Where a restore writes. Every folder is held open and everything happens by a single name
//! inside an open folder, so neither a link in the file list nor one that somebody puts there
//! meanwhile leads out of the target.
//!
//! On Unix the system looks the names up from the open folder. On Windows the
//! standard library only takes whole paths, but an open folder can be neither renamed nor deleted,
//! nor can the ones above it.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

#[cfg(unix)]
pub use unix::{Dir, Key};
#[cfg(windows)]
pub use windows::{Dir, Key};

/// What lies under a name; links are not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
    Other,
}

pub struct Found {
    pub kind: Kind,
    /// Tells whether two names mean the same file here, as on a system that ignores case.
    pub key: Key,
    /// Other names may have the same key and still be files of their own (hard links).
    pub linked: bool,
    /// Windows: what is there has another name, and this is only the short one it has as well.
    pub short: bool,
    /// As in `Entry::modified_ns`.
    pub modified_ns: i64,
    /// The size of a file, in bytes; not meant for anything else.
    pub size: u64,
    /// On Unix the owner, when it is neither root nor the agent's user.
    pub stranger: Option<u32>,
    /// On Windows a folder that others than the system, the administrators and the agent's user
    /// may change or whose rules they may change.
    pub open_to_others: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PlaceError {
    #[error("a link that must not be followed is in the way")]
    Link,
    #[error("something that is no folder is in the way")]
    NotFolder,
    #[error("this name is not possible on this system")]
    Name,
    #[error("on this system it is the short name of something else")]
    Short,
    #[error("{}", reason(.0))]
    Io(#[from] io::Error),
}

impl PlaceError {
    /// Going on makes no sense: every further file would fail the same way.
    pub fn is_full(&self) -> bool {
        matches!(self, Self::Io(error) if matches!(
            error.kind(),
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
        ))
    }
}

/// Why a folder cannot be used safely. Travels inside an [`io::Error`] to [`reason`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
#[cfg_attr(not(windows), allow(dead_code))] // On Unix an open folder needs no such check.
pub enum Unsafe {
    Exchanged,
    Nowhere,
}

impl Unsafe {
    fn text(self) -> &'static str {
        match self {
            Self::Exchanged => "the folder was exchanged for another one during the restore",
            Self::Nowhere => {
                "this drive does not say where its folders lie, so nothing can be restored there safely"
            }
        }
    }
}

/// Never the operating system's own text, which is in the system's language and may carry the
/// path.
fn reason(error: &io::Error) -> &'static str {
    let own = error.get_ref().and_then(|inner| inner.downcast_ref());
    if let Some(own) = own.copied() {
        return Unsafe::text(own);
    }
    match error.kind() {
        io::ErrorKind::PermissionDenied => "access denied",
        io::ErrorKind::NotFound => "the folder or drive is not there",
        io::ErrorKind::AlreadyExists => "something is already there",
        io::ErrorKind::ReadOnlyFilesystem => "the drive is read-only",
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "the disk is full",
        io::ErrorKind::InvalidFilename => "the name is too long or not possible here",
        _ if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) => {
            "in use by another program"
        }
        // Windows lets only administrators or the developer mode create links.
        _ if cfg!(windows) && error.raw_os_error() == Some(1314) => {
            "the agent has no right to create links"
        }
        _ => "write error",
    }
}

/// What of the rights in the backup may come back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handover {
    pub owner: bool,
    /// The bits that let a program run as its owner or group.
    pub special: bool,
}

/// What the backup has but the restored entry has not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lacking {
    pub owner: bool,
    /// The bits that let a program run as its owner or group were left out.
    pub special: bool,
}

/// Parts of an absolute protocol path: where it starts (`/`, `C:`, `//nas/share`) and the names
/// below. `None` when this system has no such start.
pub fn split(path: &str) -> Option<(&str, Vec<&str>)> {
    split_for(path, cfg!(windows))
}

fn split_for(path: &str, windows: bool) -> Option<(&str, Vec<&str>)> {
    let bytes = path.as_bytes();
    let start = if !windows {
        if path.starts_with("//") || !path.starts_with('/') {
            return None;
        }
        1
    } else if let Some(share) = path.strip_prefix("//") {
        let host = share.find('/')? + 1;
        let end = share[host..].find('/').map(|end| host + end);
        2 + end.unwrap_or(share.len())
    } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        2
    } else {
        return None;
    };
    let names = path[start..].split('/').filter(|name| !name.is_empty());
    Some((&path[..start], names.collect()))
}

/// Links in front of a restored path that may be followed, one after the other.
const MAX_LINKS: u32 = 40;

/// What waiting in vain for files that other programs hold has cost one restore so far, shared by
/// all its folders; only Windows has such files.
#[derive(Clone, Default)]
pub struct Budget(#[cfg_attr(not(windows), allow(dead_code))] Arc<AtomicU64>);

pub struct Resolved {
    pub dir: Dir,
    /// Folders that were not there and were made, only for the agent's own user.
    pub made: bool,
    /// The last one is among them.
    pub new: bool,
    /// It, or one it was reached through by [`Resolved::descend`], belongs to somebody else than
    /// root or the agent's user (Unix), or others may change it (Windows).
    pub strange: bool,
}

/// Opens a folder the admin or the system named, never one only the file list names, and makes what
/// is missing of it; with `private` for the agent alone. Links are only followed where nobody but
/// the system's administrator or the agent's user could have put them: anybody else could lead a
/// restore with the agent's rights to a place of their choice.
pub fn resolve(path: &str, private: bool, budget: &Budget) -> Result<Resolved, PlaceError> {
    let (start, names) = split(path).ok_or(PlaceError::Name)?;
    let mut dirs = vec![Dir::start(start, budget)?];
    let mut names: Vec<String> = names.into_iter().rev().map(str::to_owned).collect();
    let (mut made, mut new, mut links) = (false, false, 0);
    while let Some(name) = names.pop() {
        // Only the target of a link can say these.
        match name.as_str() {
            "." => continue,
            ".." => {
                if dirs.len() > 1 {
                    dirs.pop();
                }
                continue;
            }
            _ => {}
        }
        if !name_ok(&name) {
            return Err(PlaceError::Name);
        }
        let dir = dirs.last().ok_or(PlaceError::NotFolder)?;
        new = false;
        let next = match dir.look(&name)?.map(|found| found.kind) {
            Some(Kind::Folder) => dir.open(&name)?,
            None => {
                match private {
                    true => dir.make_private(&name)?,
                    false => dir.make(&name)?,
                }
                (made, new) = (true, true);
                dir.open(&name)?
            }
            Some(Kind::Link) => {
                links += 1;
                let target = dir.trusted_link(&name)?.filter(|_| links <= MAX_LINKS);
                let target = target.ok_or(PlaceError::Link)?;
                if target.starts_with('/') {
                    dirs.truncate(1);
                }
                let parts = target.rsplit('/').filter(|part| !part.is_empty());
                names.extend(parts.map(str::to_owned));
                continue;
            }
            Some(Kind::File | Kind::Other) => return Err(PlaceError::NotFolder),
        };
        dirs.push(next);
    }
    let dir = dirs.pop().ok_or(PlaceError::NotFolder)?;
    let strange = dir.is_strange();
    Ok(Resolved {
        dir,
        made,
        new,
        strange,
    })
}

impl Resolved {
    /// Goes on into folders whose names come from the file list, and makes what is missing. No link
    /// is followed here, not even one that this agent wrote: the list says where that one leads.
    pub fn descend(mut self, names: &[&str]) -> Result<Self, PlaceError> {
        for name in names {
            self.new = false;
            match find(&self.dir, name)?.map(|found| found.kind) {
                Some(Kind::Folder) => {}
                Some(Kind::Link) => return Err(PlaceError::Link),
                Some(Kind::File | Kind::Other) => return Err(PlaceError::NotFolder),
                None => {
                    self.dir.make(name)?;
                    (self.made, self.new) = (true, true);
                }
            }
            self.dir = self.dir.open(name)?;
            self.strange |= self.dir.is_strange();
        }
        Ok(self)
    }
}

/// The file that keeps a folder in its place on Windows, see `windows.rs`. It goes by itself when
/// the agent ends; only a power failure can leave one behind.
pub fn is_guard(name: &str) -> bool {
    name.starts_with(GUARD_START) && name.ends_with(GUARD_END)
}

const GUARD_START: &str = ".hangar-backup-restore.";
const GUARD_END: &str = ".guard";

/// What is there under a name from the file list.
pub fn find(dir: &Dir, name: &str) -> Result<Option<Found>, PlaceError> {
    if !name_ok(name) {
        return Err(PlaceError::Name);
    }
    match dir.look(name)? {
        Some(found) if found.short => Err(PlaceError::Short),
        found => Ok(found),
    }
}

/// Whether the system can have a file of this name, which `validate_path` has passed.
fn name_ok(name: &str) -> bool {
    !cfg!(windows) || windows_name_ok(name)
}

/// Windows reads some names as devices, drives or streams, and cuts dots and spaces off the end.
/// With the long form of paths it could store most of them, but hardly any program could open them
/// again.
fn windows_name_ok(name: &str) -> bool {
    const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let bad = |c: char| c < ' ' || "<>:\"/\\|?*".contains(c);
    if name.is_empty() || name.contains(bad) || name.ends_with(['.', ' ']) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches(' ').to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|device| {
        let rest = stem.strip_prefix(device).map(str::chars);
        rest.is_some_and(|mut rest| {
            matches!(rest.next(), Some('0'..='9' | '¹' | '²' | '³')) && rest.next().is_none()
        })
    });
    !numbered && !DEVICES.contains(&stem.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_starts_where_its_system_starts() {
        assert_eq!(split_for("/", false), Some(("/", vec![])));
        assert_eq!(split_for("/a/b", false), Some(("/", vec!["a", "b"])));
        assert_eq!(split_for("//nas/share/a", false), None);
        assert_eq!(split_for("C:/a", false), None);
        assert_eq!(split_for("C:", true), Some(("C:", vec![])));
        assert_eq!(split_for("C:/a/b", true), Some(("C:", vec!["a", "b"])));
        let share = Some(("//nas/share", vec!["a"]));
        assert_eq!(split_for("//nas/share/a", true), share);
        assert_eq!(
            split_for("//nas/share", true),
            Some(("//nas/share", vec![]))
        );
        assert_eq!(split_for("//nas", true), None);
        assert_eq!(split_for("/a", true), None);
    }

    #[test]
    fn names_windows_would_read_as_something_else_are_refused() {
        for name in [
            "a:b", "a\\b", "x.", "x ", "..", "NUL", "nul.txt", "con .a", "COM1", "lpt9.log",
            "COM²", "a*", "a\u{1}", "CONIN$",
        ] {
            assert!(!windows_name_ok(name), "{name}");
        }
        for name in [
            ".git",
            "Ä ö.txt",
            "com",
            "com10",
            "console",
            "nul1",
            "a.b.c",
        ] {
            assert!(windows_name_ok(name), "{name}");
        }
    }
}
