//! Linux and macOS: the accounts of people and the folders their desktop names.

use std::fs;
use std::path::Path;
#[cfg(any(not(target_os = "macos"), test))]
use std::path::PathBuf;

use hangar_backup_protocol::ease::FolderKind;

use super::User;

#[cfg(not(target_os = "macos"))]
pub const PLACES: &[(FolderKind, &str)] = &[
    (FolderKind::Documents, "Documents"),
    (FolderKind::Pictures, "Pictures"),
    (FolderKind::Desktop, "Desktop"),
    (FolderKind::Music, "Music"),
    (FolderKind::Videos, "Videos"),
    (FolderKind::SavedGames, ".local/share/Steam/userdata"),
];

#[cfg(target_os = "macos")]
pub const PLACES: &[(FolderKind, &str)] = &[
    (FolderKind::Documents, "Documents"),
    (FolderKind::Pictures, "Pictures"),
    (FolderKind::Desktop, "Desktop"),
    (FolderKind::Music, "Music"),
    (FolderKind::Videos, "Movies"),
    (
        FolderKind::SavedGames,
        "Library/Application Support/Steam/userdata",
    ),
];

#[cfg(not(target_os = "macos"))]
pub const BROWSERS: &[&str] = &[
    ".mozilla/firefox",
    ".config/google-chrome",
    ".config/chromium",
    ".config/microsoft-edge",
    ".config/BraveSoftware/Brave-Browser",
    "snap/firefox/common/.mozilla/firefox",
];

#[cfg(target_os = "macos")]
pub const BROWSERS: &[&str] = &[
    "Library/Application Support/Firefox/Profiles",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/BraveSoftware/Brave-Browser",
];

#[cfg(not(target_os = "macos"))]
pub fn users(_scratch: &Path) -> Vec<User> {
    let accounts = fs::read_to_string("/etc/passwd").unwrap_or_default();
    people(&accounts)
        .into_iter()
        .map(|(name, home)| {
            let moved = user_dirs(&home);
            User { name, home, moved }
        })
        .collect()
}

/// macOS keeps its accounts elsewhere; every person has a folder below `/Users`.
#[cfg(target_os = "macos")]
pub fn users(_scratch: &Path) -> Vec<User> {
    let mut users: Vec<User> = fs::read_dir("/Users")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let person = !name.starts_with('.') && name != "Shared" && name != "Guest";
            person.then(|| User {
                home: entry.path(),
                moved: Vec::new(),
                name,
            })
        })
        .collect();
    users.sort_by(|a, b| a.name.cmp(&b.name));
    users
}

/// Name and home of the accounts somebody signs in to: root, and those from 1000 on that have a
/// shell.
#[cfg(any(not(target_os = "macos"), test))]
fn people(passwd: &str) -> Vec<(String, PathBuf)> {
    passwd
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let uid: u32 = fields.nth(1)?.parse().ok()?;
            let home = fields.nth(2)?;
            let shell = fields.next()?;
            let signs_in = !shell.ends_with("/nologin") && !shell.ends_with("/false");
            let person = uid == 0 || ((1000..65534).contains(&uid) && signs_in);
            (person && home.len() > 1 && home.starts_with('/'))
                .then(|| (name.to_owned(), PathBuf::from(home)))
        })
        .collect()
}

/// What `~/.config/user-dirs.dirs` says. The file is its user's, and read with the rights of the
/// agent: no link is followed, nothing waits, and only a little is read.
#[cfg(not(target_os = "macos"))]
fn user_dirs(home: &Path) -> Vec<(FolderKind, Option<PathBuf>)> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    // A linked folder may lead to a server that answers never.
    if !super::is_folder(&home.join(".config"), home) {
        return Vec::new();
    }
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join(".config/user-dirs.dirs"));
    let mut text = String::new();
    let read = opened
        .ok()
        .filter(|file| file.metadata().is_ok_and(|meta| meta.is_file()))
        .is_some_and(|file| file.take(64 * 1024).read_to_string(&mut text).is_ok());
    match read {
        true => named(&text, home),
        false => Vec::new(),
    }
}

/// The lines `XDG_DOCUMENTS_DIR="$HOME/Dokumente"`.
#[cfg(any(not(target_os = "macos"), test))]
fn named(text: &str, home: &Path) -> Vec<(FolderKind, Option<PathBuf>)> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            let kind = match key {
                "XDG_DOCUMENTS_DIR" => FolderKind::Documents,
                "XDG_PICTURES_DIR" => FolderKind::Pictures,
                "XDG_DESKTOP_DIR" => FolderKind::Desktop,
                "XDG_MUSIC_DIR" => FolderKind::Music,
                "XDG_VIDEOS_DIR" => FolderKind::Videos,
                _ => return None,
            };
            let value = value.strip_prefix('"')?.strip_suffix('"')?;
            let value = value.replace("\\\"", "\"").replace("\\\\", "\\");
            let at = match value.strip_prefix("$HOME") {
                Some("" | "/") => None,
                Some(below) => Some(home.join(below.strip_prefix('/')?)),
                None => Some(PathBuf::from(&value)).filter(|path| path.is_absolute()),
            };
            Some((kind, at))
        })
        .collect()
}

/// Whether `path` lies on a file system of a server, told by the mounts before the path is asked
/// for: a dead one answers never. macOS is not looked at.
pub fn on_network(path: &Path) -> bool {
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    remote(&mounts, path)
}

fn remote(mountinfo: &str, path: &Path) -> bool {
    let holding = mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let point = before.split(' ').nth(4)?.replace("\\040", " ");
            let kind = after.split(' ').next()?;
            path.starts_with(&point).then_some((point.len(), kind))
        })
        // Of two on the same folder the later one covers the earlier.
        .max_by_key(|(length, _)| *length);
    holding.is_some_and(|(_, kind)| {
        matches!(
            kind,
            "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "autofs" | "9p" | "ceph" | "afs" | "fuse"
        ) || kind.starts_with("fuse.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_on_a_server_is_told_by_its_mount() {
        let mounts = "\
22 1 8:2 / / rw - ext4 /dev/sda2 rw
30 22 0:50 / /home/anna/nas rw - nfs4 nas:/a rw
31 22 0:51 / /home/anna/My\\040Cloud rw - fuse.rclone cloud: rw";
        assert!(remote(mounts, Path::new("/home/anna/nas/photos")));
        assert!(remote(mounts, Path::new("/home/anna/My Cloud")));
        assert!(!remote(mounts, Path::new("/home/anna/nasty")));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_linked_config_folder_is_not_followed() {
        let dir = crate::testutil::TempDir::new("folders-config");
        let home = dir.path().join("anna");
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        let line = "XDG_MUSIC_DIR=\"/data/music\"";
        fs::write(elsewhere.join("user-dirs.dirs"), line).unwrap();
        std::os::unix::fs::symlink(&elsewhere, home.join(".config")).unwrap();
        assert_eq!(user_dirs(&home), []);
    }

    #[test]
    fn people_are_those_who_sign_in() {
        let passwd = "\
root:x:0:0:root:/root:/bin/bash
daemon:x:1:1::/usr/sbin:/usr/sbin/nologin
anna:x:1000:1000::/home/anna:/bin/zsh
build:x:1001:1001::/var/lib/build:/usr/sbin/nologin
nobody:x:65534:65534::/nonexistent:/usr/sbin/nologin";
        let names: Vec<_> = people(passwd).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["root", "anna"]);
    }

    #[test]
    fn the_desktop_says_where_the_folders_are() {
        let home = Path::new("/home/anna");
        let text = "# c\nXDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\nXDG_DESKTOP_DIR=\"$HOME/\"\nXDG_MUSIC_DIR=\"/data/music\"\nXDG_VIDEOS_DIR=\"relative\"";
        assert_eq!(
            named(text, home),
            [
                (FolderKind::Documents, Some(home.join("Dokumente"))),
                (FolderKind::Desktop, None),
                (FolderKind::Music, Some("/data/music".into())),
                (FolderKind::Videos, None),
            ]
        );
    }
}
