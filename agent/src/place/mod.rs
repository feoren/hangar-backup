//! Where a restore writes. Every folder is held open and everything happens by a single name
//! inside an open folder, so neither a link in the file list nor one that somebody puts there
//! meanwhile leads out of the target.
//!
//! On Unix the system looks the names up from the open folder. On Windows the
//! standard library only takes whole paths, but an open folder can be neither renamed nor deleted,
//! nor can the ones above it.

mod own;
mod private;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

#[cfg(windows)]
pub use own::id_of;
pub use own::{id_at, Own, Places};
pub use private::{holds_other_files, own_file, own_folder, Private};
#[cfg(unix)]
pub use unix::{finish_file, finish_placed, move_new, Dir, Key, Placer};
#[cfg(windows)]
pub use windows::{finish_file, finish_placed, move_new, Dir, Key, Placer};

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
    /// On Windows a folder that whoever signs in may read or change; `false` on Unix, where
    /// `stranger` tells.
    pub exposed: bool,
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
    #[error("the folders are nested too deeply for this system")]
    Deep,
    #[error("{}", reason(.0))]
    Io(#[from] io::Error),
}

impl PlaceError {
    /// Going on makes no sense: every further file would fail the same way.
    pub fn is_full(&self) -> bool {
        matches!(self, Self::Io(error) if full(error))
    }

    /// It is one of the agent's own folders or files.
    pub fn is_own(&self) -> bool {
        matches!(self, Self::Io(error) if error.get_ref().and_then(|inner| inner.downcast_ref())
            == Some(&Unsafe::Own))
    }
}

/// Whether an error says that the disk, or the share of it this user may take, is full.
pub fn full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

/// Why a folder cannot be used safely. Travels inside an [`io::Error`] to [`reason`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
#[cfg_attr(not(windows), allow(dead_code))] // On Unix an open folder needs no such check.
pub enum Unsafe {
    Exchanged,
    Nowhere,
    Own,
    /// Only for an order that follows no link.
    Letter,
    /// The same.
    Network,
}

impl Unsafe {
    fn text(self) -> &'static str {
        match self {
            Self::Own => "it belongs to the Hangar Backup agent, which no restore writes to",
            Self::Exchanged => "the folder was exchanged for another one during the restore",
            Self::Nowhere => {
                "this drive does not say where its folders lie, so nothing can be restored there safely"
            }
            Self::Letter => {
                "this drive letter stands for a folder elsewhere, and this restore follows no link"
            }
            Self::Network => {
                "it lies on another computer, which alone knows what is a link there, and this restore follows none"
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
    /// A folder that was there keeps its owner, permissions and time: it may not be the one that was
    /// backed up. Only for an order that follows no link.
    pub rights: bool,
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

/// Folders inside each other that a restore goes into. On Unix it holds every one on the way open,
/// and a process has only so many of those; some stay free for everything else.
pub fn deepest() -> usize {
    #[cfg(unix)]
    {
        use rustix::process::{getrlimit, Resource};
        let open = getrlimit(Resource::Nofile).current;
        let open = open.and_then(|open| usize::try_from(open).ok());
        open.unwrap_or(usize::MAX)
            .saturating_sub(128)
            .clamp(64, 4096)
    }
    #[cfg(not(unix))]
    {
        usize::MAX
    }
}

/// Links in front of a restored path that may be followed, one after the other.
const MAX_LINKS: u32 = 40;

/// What all folders of one restore share.
#[derive(Clone, Default)]
pub struct Budget {
    /// What waiting in vain for files that other programs hold has cost so far; only Windows has
    /// such files.
    #[cfg_attr(not(windows), allow(dead_code))]
    spent: Arc<AtomicU64>,
    own: Arc<Own>,
    /// See [`Budget::without_links`].
    no_links: bool,
}

impl Budget {
    /// For a restore, which must leave the agent's own things alone.
    pub fn keeping_out(places: &Places) -> Self {
        Self {
            own: Arc::new(Own::new(places)),
            ..Self::default()
        }
    }

    /// For an order that may follow no link at all, from the drive or `/` down: whoever gave it does
    /// not have the rights of the agent. Not even a link that only an administrator could have made
    /// counts then, and nothing where this system cannot tell whether there is one.
    pub fn without_links(self) -> Self {
        Self {
            no_links: true,
            ..self
        }
    }
}

pub struct Resolved {
    pub dir: Dir,
    /// Folders that were not there and were made, only for the agent's own user.
    pub made: bool,
    /// One above the last is among them.
    pub made_above: bool,
    /// The last one is among them.
    pub new: bool,
    /// It, or one it was reached through by [`Resolved::descend`], belongs to somebody else than
    /// root or the agent's user (Unix), or whoever signs in may read or change it (Windows).
    pub exposed: bool,
}

/// Opens a folder the admin or the system named, never one only the file list names, and makes what
/// is missing of it; with `private` for the agent alone. Links are only followed where nobody but
/// the system's administrator or the agent's user could have put them: anybody else could lead a
/// restore with the agent's rights to a place of their choice. After [`Budget::without_links`] none is.
pub fn resolve(path: &str, private: bool, budget: &Budget) -> Result<Resolved, PlaceError> {
    let (start, names) = split(path).ok_or(PlaceError::Name)?;
    if names.len() > deepest() {
        return Err(PlaceError::Deep);
    }
    let mut dirs = vec![Dir::start(start, budget)?];
    let mut names: Vec<String> = names.into_iter().rev().map(str::to_owned).collect();
    let (mut made, mut made_above, mut new, mut links) = (false, false, false, 0);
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
                made_above |= !names.is_empty();
                dir.open(&name)?
            }
            Some(Kind::Link) if budget.no_links => return Err(PlaceError::Link),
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
    let exposed = dir.is_exposed();
    Ok(Resolved {
        dir,
        made,
        made_above,
        new,
        exposed,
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
            self.exposed |= self.dir.is_exposed();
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
    dir.spare(name)?;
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
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::paths;
    use crate::testutil::TempDir;

    /// `<test>/agent/hooks`, with `agent` kept out of the restore.
    fn kept(test: &str) -> (TempDir, Budget) {
        let temp = TempDir::new(test);
        fs::create_dir_all(temp.path().join("agent/hooks")).unwrap();
        // Unix follows a link only in a folder nobody else can write to.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let budget = Budget::keeping_out(&Places {
            folders: vec![temp.path().join("agent")],
            files: Vec::new(),
        });
        (temp, budget)
    }

    fn enter(path: &Path, budget: &Budget) -> Result<(), PlaceError> {
        resolve(&paths::to_protocol(path).unwrap(), false, budget).map(drop)
    }

    fn assert_own(path: &Path, budget: &Budget) {
        let ended = enter(path, budget);
        assert!(
            ended.as_ref().is_err_and(PlaceError::is_own),
            "{path:?}: {ended:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_short_name_does_not_lead_into_the_agents_folders() {
        use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let temp = TempDir::new("own-short");
        let long = temp.path().join("agent folder with a long name");
        fs::create_dir_all(long.join("hooks")).unwrap();
        let budget = Budget::keeping_out(&Places {
            folders: vec![long.clone()],
            files: Vec::new(),
        });
        let wide: Vec<u16> = long.as_os_str().encode_wide().chain([0]).collect();
        let mut short = [0_u16; 1024];
        // SAFETY: the path ends with a zero, and the call writes at most the length of `short`.
        let length =
            unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), short.len() as u32) };
        let short = std::ffi::OsString::from_wide(&short[..length as usize]);
        let short = Path::new(&short);
        if length == 0 || short.file_name() == long.file_name() {
            eprintln!("skipped: this drive keeps no short names");
            return;
        }
        assert_own(short, &budget);
        assert_own(&short.join("hooks"), &budget);
    }

    /// A junction is never followed on Windows; a link of one's own is on Unix, and then the folder
    /// it leads to is known.
    #[test]
    fn a_link_does_not_lead_into_the_agents_folders() {
        let (temp, budget) = kept("own-link");
        let (hooks, link) = (temp.path().join("agent/hooks"), temp.path().join("link"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&hooks, &link).unwrap();
            assert_own(&link, &budget);
        }
        #[cfg(windows)]
        {
            let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
            let made = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J", &plain(&link), &plain(&hooks)])
                .output()
                .unwrap();
            assert!(made.status.success());
            let ended = enter(&link, &budget);
            assert!(matches!(ended, Err(PlaceError::Link)), "{ended:?}");
            fs::remove_dir(&link).unwrap();
        }
    }

    /// The own drive as a share: the system names another path, the folders are the same ones.
    #[cfg(windows)]
    #[test]
    fn a_share_of_the_own_drive_does_not_lead_into_the_agents_folders() {
        let (temp, budget) = kept("own-share");
        let real = temp.path().to_str().unwrap().replace(r"\\?\", "");
        let (drive, rest) = real.split_at(2);
        let share = format!(r"\\localhost\{}${rest}", &drive[..1]);
        if fs::metadata(&share).is_err() {
            eprintln!("skipped: the drive cannot be reached as a share by this user");
            return;
        }
        let share = Path::new(&share);
        assert_own(&share.join("agent"), &budget);
        assert_own(&share.join(r"agent\hooks"), &budget);
    }

    #[test]
    fn a_folder_made_after_the_restore_began_is_kept_out_too() {
        let temp = TempDir::new("own-later");
        let later = temp.path().join("later");
        let budget = Budget::keeping_out(&Places {
            folders: vec![later.clone()],
            files: vec![temp.path().join("service")],
        });
        let top = paths::to_protocol(temp.path()).unwrap();
        let top = resolve(&top, false, &budget).unwrap();
        // Not there yet: the restore may not make it either.
        for name in ["later", "service"] {
            assert!(top.dir.make(name).is_err(), "{name}");
            assert!(top.dir.create(name).is_err(), "{name}");
        }
        fs::create_dir_all(later.join("inside")).unwrap();
        assert_own(&later, &budget);
        assert_own(&later.join("inside"), &budget);
        assert!(find(&top.dir, "later").is_err_and(|error| error.is_own()));
    }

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
