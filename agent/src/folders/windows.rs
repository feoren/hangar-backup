//! Windows: the profiles the registry lists, and where each has its folders. A profile that is not
//! loaded is read from a copy of its registry, so nothing of the user changes.

use std::ffi::{c_void, OsStr};
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};

use hangar_backup_protocol::ease::FolderKind;
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegLoadAppKeyW, RegOpenKeyExW, HKEY,
    HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};

use super::User;
use crate::real;

pub const PLACES: &[(FolderKind, &str)] = &[
    (FolderKind::Documents, "Documents"),
    (FolderKind::Pictures, "Pictures"),
    (FolderKind::Desktop, "Desktop"),
    (FolderKind::Music, "Music"),
    (FolderKind::Videos, "Videos"),
    (FolderKind::SavedGames, "Saved Games"),
];

pub const BROWSERS: &[&str] = &[
    "AppData\\Roaming\\Mozilla\\Firefox\\Profiles",
    "AppData\\Local\\Google\\Chrome\\User Data",
    "AppData\\Local\\Microsoft\\Edge\\User Data",
    "AppData\\Local\\BraveSoftware\\Brave-Browser\\User Data",
    "AppData\\Roaming\\Opera Software\\Opera Stable",
];

/// The names the registry gives the folders.
const VALUES: &[(FolderKind, &str)] = &[
    (FolderKind::Documents, "Personal"),
    (FolderKind::Pictures, "My Pictures"),
    (FolderKind::Desktop, "Desktop"),
    (FolderKind::Music, "My Music"),
    (FolderKind::Videos, "My Video"),
    (
        FolderKind::SavedGames,
        "{4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4}",
    ),
];

const PROFILES: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList";
const SHELL_FOLDERS: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\User Shell Folders";
/// Larger than a user's registry gets.
const MAX_HIVE: u64 = 256 * 1024 * 1024;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened here and is closed once.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn open(parent: HKEY, path: &str) -> Option<Key> {
    let path = wide(path);
    let mut key: HKEY = null_mut();
    // SAFETY: the path ends with a zero, and the call writes into `key` only.
    let asked = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ, &raw mut key) };
    (asked == 0).then_some(Key(key))
}

/// A text as it stands, variables and all.
fn text(key: &Key, name: &str) -> Option<String> {
    let name = wide(name);
    let mut buffer = [0_u16; 1024];
    let mut bytes = size_of_val(&buffer) as u32;
    let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    // SAFETY: the buffer is given with its size in bytes.
    let asked = unsafe {
        RegGetValueW(
            key.0,
            null(),
            name.as_ptr(),
            kinds,
            null_mut(),
            buffer.as_mut_ptr().cast::<c_void>(),
            &raw mut bytes,
        )
    };
    if asked != 0 {
        return None;
    }
    let end = buffer.iter().position(|unit| *unit == 0)?;
    String::from_utf16(&buffer[..end]).ok()
}

fn subkeys(key: &Key) -> Vec<String> {
    let mut names = Vec::new();
    for index in 0.. {
        let mut name = [0_u16; 256];
        let mut length = name.len() as u32;
        // SAFETY: the buffer is given with its length; nothing else is asked for.
        let asked = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                name.as_mut_ptr(),
                &raw mut length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if asked != 0 {
            break;
        }
        names.push(String::from_utf16_lossy(&name[..length as usize]));
    }
    names
}

pub fn users(scratch: &Path) -> Vec<User> {
    let Some(profiles) = open(HKEY_LOCAL_MACHINE, PROFILES) else {
        return Vec::new();
    };
    let mut users: Vec<User> = subkeys(&profiles)
        .into_iter()
        // Accounts of people, of a domain or of Entra; the others are the system's own.
        .filter(|sid| sid.starts_with("S-1-5-21-") || sid.starts_with("S-1-12-1-"))
        .filter_map(|sid| {
            let profile = open(profiles.0, &sid)?;
            let home = expand(&text(&profile, "ProfileImagePath")?, None)?;
            let name = home.file_name()?.to_str()?.to_owned();
            if !home.is_dir() {
                return None;
            }
            let moved = moved(&sid, &home, scratch);
            Some(User { name, home, moved })
        })
        .collect();
    users.sort_by(|a, b| a.name.cmp(&b.name));
    users
}

/// Where the user's own registry has the folders.
fn moved(sid: &str, home: &Path, scratch: &Path) -> Vec<(FolderKind, Option<PathBuf>)> {
    if let Some(loaded) = open(HKEY_USERS, &format!("{sid}\\{SHELL_FOLDERS}")) {
        return read(&loaded, home);
    }
    // A name of its own for each question.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("{}{}-{next}", super::COPY_PREFIX, std::process::id());
    let copy = scratch.join(name);
    let found = fs::create_dir_all(&copy)
        .ok()
        .and_then(|()| from_copy(&home.join("NTUSER.DAT"), &copy, home));
    super::remove_copy(&copy);
    found.unwrap_or_default()
}

fn from_copy(hive: &Path, into: &Path, home: &Path) -> Option<Vec<(FolderKind, Option<PathBuf>)>> {
    let copy = into.join("NTUSER.DAT");
    plain_copy(hive, &copy).ok()?;
    // What was written last may only be in its logs.
    for suffix in [".LOG1", ".LOG2"] {
        let with = |path: &Path| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            PathBuf::from(name)
        };
        let _ = plain_copy(&with(hive), &with(&copy));
    }
    let path = wide(&copy);
    let mut root: HKEY = null_mut();
    // SAFETY: the path ends with a zero, and the call writes into `root` only.
    let loaded = unsafe { RegLoadAppKeyW(path.as_ptr(), &raw mut root, KEY_READ, 0, 0) };
    if loaded != 0 {
        return None;
    }
    let root = Key(root);
    let folders = open(root.0, SHELL_FOLDERS)?;
    Some(read(&folders, home))
}

/// The file itself, not what a link in its place leads to: the profile is its user's to change.
fn plain_copy(from: &Path, to: &Path) -> io::Result<()> {
    // Its user can hold it back for ever with an oplock, and the list with it.
    let file = real::bounded(real::PATIENCE, || {
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(from)
    })?;
    let meta = file.metadata()?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !meta.is_file()
        || meta.len() > MAX_HIVE
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut to = OpenOptions::new().write(true).create_new(true).open(to)?;
    io::copy(&mut file.take(MAX_HIVE), &mut to).map(drop)
}

fn read(key: &Key, home: &Path) -> Vec<(FolderKind, Option<PathBuf>)> {
    VALUES
        .iter()
        .filter_map(|(kind, name)| {
            let at = expand(&text(key, name)?, Some(home))?;
            Some((*kind, on_this_computer(&at).then_some(at)))
        })
        .collect()
}

/// A path of the registry with the variables of the profile filled in; `None` for one that needs
/// more than that.
fn expand(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let mut text = replace(value, "%SystemDrive%", &drive);
    if let Some(home) = home {
        text = replace(&text, "%USERPROFILE%", home.to_str()?);
    }
    (!text.contains('%')).then(|| PathBuf::from(text))
}

/// The names of variables are the same however they are written.
fn replace(text: &str, name: &str, with: &str) -> String {
    match text.to_ascii_lowercase().find(&name.to_ascii_lowercase()) {
        Some(at) => format!("{}{with}{}", &text[..at], &text[at + name.len()..]),
        None => text.to_owned(),
    }
}

/// Drive letters that lead elsewhere are not seen by the service, and a redirected folder is only
/// taken on a drive of this computer, see [`on_this_computer`].
pub fn on_network(_path: &Path) -> bool {
    false
}

/// Only a drive of this computer is looked at: asking for a path on the network would sign the
/// computer in to whatever server a user names.
fn on_this_computer(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let mut letters = text.chars();
    let lettered = letters.next().is_some_and(|c| c.is_ascii_alphabetic())
        && letters.next() == Some(':')
        && letters.next() == Some('\\');
    if !lettered {
        return false;
    }
    let root = wide(&text[..3]);
    // SAFETY: the root ends with a zero.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    kind == DRIVE_FIXED || kind == DRIVE_REMOVABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_of_the_registry_is_filled_in_and_never_one_on_the_network() {
        let home = Path::new("C:\\Users\\anna");
        assert_eq!(
            expand("%userprofile%\\Documents", Some(home)),
            Some(home.join("Documents"))
        );
        assert_eq!(expand("%HOMESHARE%\\Documents", Some(home)), None);
        assert!(!on_this_computer(Path::new("\\\\nas\\anna")));
        assert!(!on_this_computer(Path::new("Documents")));
    }

    #[test]
    fn a_registry_is_read_from_a_copy_and_nothing_else_is_taken_for_one() {
        let dir = crate::testutil::TempDir::new("folders-hive");
        let hive = dir.path().join("NTUSER.DAT");
        std::fs::write(&hive, b"not a registry").unwrap();
        let scratch = dir.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        assert_eq!(from_copy(&hive, &scratch, dir.path()), None);
        assert_eq!(std::fs::read(&hive).unwrap(), b"not a registry");
    }

    #[test]
    fn a_registry_its_user_holds_back_is_given_up_and_not_waited_for() {
        let dir = crate::testutil::TempDir::new("folders-held");
        let hive = dir.path().join("NTUSER.DAT");
        std::fs::write(&hive, b"held").unwrap();
        let _held = crate::testutil::oplock::Holder::new(&hive);
        let (told, done) = std::sync::mpsc::channel();
        let (from, to) = (hive.clone(), dir.path().join("copy"));
        std::thread::spawn(move || told.send(plain_copy(&from, &to).is_err()));
        let waited = real::PATIENCE + std::time::Duration::from_secs(20);
        assert_eq!(done.recv_timeout(waited), Ok(true));
    }

    /// Looks at the accounts of the computer it runs on, and prints only how many.
    #[test]
    #[ignore = "asks about the accounts of this computer"]
    fn the_accounts_of_this_computer_are_found() {
        let dir = crate::testutil::TempDir::new("folders-real");
        let found = super::super::known(dir.path());
        println!("{} folders", found.len());
        assert!(!found.is_empty());
    }
}
