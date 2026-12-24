//! The folders worth a backup, of everybody who has an account on the computer. The agent runs as
//! the system, so it looks into the profiles itself. Only names are asked for: nothing is listed and
//! no file is opened, so nothing that lies only in a cloud is fetched.
//!
//! What a profile says of its own folders is its user's word. It is only ever used as a path to
//! offer the admin, never on the network, and nothing is written.

use std::path::{Path, PathBuf};

use hangar_backup_protocol::agent::MAX_KNOWN_FOLDERS;
use hangar_backup_protocol::ease::{FolderKind, KnownFolder, BROWSER_CACHES};

use crate::log::log;
use crate::paths;

#[cfg_attr(windows, path = "folders/windows.rs")]
#[cfg_attr(not(windows), path = "folders/unix.rs")]
mod system;

/// A user of the computer.
struct User {
    name: String,
    home: PathBuf,
    /// The folders that lie elsewhere than usual; `None` for one that is switched off.
    moved: Vec<(FolderKind, Option<PathBuf>)>,
}

/// `scratch` is a folder only the agent may enter, for what has to be copied to be read.
pub fn known(scratch: &Path) -> Vec<KnownFolder> {
    #[cfg(feature = "test-hooks")]
    crate::testing::before_listing();
    let mut found: Vec<KnownFolder> = system::users(scratch).iter().flat_map(of).collect();
    found.truncate(MAX_KNOWN_FOLDERS);
    found
}

/// Removes what an agent that was killed left of its copies of registries.
pub fn sweep(scratch: &Path) {
    for entry in std::fs::read_dir(scratch).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(COPY_PREFIX) {
            remove_copy(&entry.path());
        }
    }
}

pub(crate) const COPY_PREFIX: &str = "hive-";

fn remove_copy(folder: &Path) {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            log(format!("a copy of a registry stays behind: {error}"));
        }
        _ => {}
    }
}

/// Whether there is a folder at `at`, with no link on the way there from the home, or from the top
/// for one that lies elsewhere: behind a link there may be a server, which asking would sign in to.
fn is_folder(at: &Path, home: &Path) -> bool {
    // Behind `..` lies something else than what the parts before it were looked at for.
    // By name: in the long form of Windows `..` is not parsed as the parent.
    let climbs = at.components().any(|part| part.as_os_str() == "..");
    if climbs || system::on_network(at) {
        return false;
    }
    let below: Vec<&Path> = at
        .ancestors()
        .take_while(|folder| *folder != home && !folder.as_os_str().is_empty())
        .collect();
    // From the top down, so nothing is asked for behind a link.
    below
        .iter()
        .rev()
        .all(|folder| folder.symlink_metadata().is_ok_and(|found| found.is_dir()))
}

fn of(user: &User) -> Vec<KnownFolder> {
    let usual = system::PLACES.iter().map(|(kind, below)| {
        let moved = user.moved.iter().find(|(moved, _)| moved == kind);
        let at = match moved {
            Some((_, at)) => at.clone(),
            None => Some(user.home.join(below)),
        };
        (*kind, at, &[][..])
    });
    let browsers = system::BROWSERS.iter().map(|below| {
        let at = Some(user.home.join(below));
        (FolderKind::Browser, at, BROWSER_CACHES)
    });
    usual
        .chain(browsers)
        .filter_map(|(kind, at, caches)| {
            let at = at.filter(|at| *at != user.home)?;
            // A link would be backed up as a link only, and may lead onto the network.
            if !is_folder(&at, &user.home) {
                return None;
            }
            let path = paths::to_protocol(&at).ok()?;
            let exclude = caches.iter().map(|cache| format!("{path}/**/{cache}"));
            Some(KnownFolder {
                kind,
                exclude: exclude.collect(),
                user: user.name.clone(),
                path,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::pattern::Excludes;

    use super::*;
    use crate::device::platform;
    use crate::testutil::TempDir;

    fn user(home: &Path) -> User {
        User {
            name: "anna".into(),
            home: home.to_owned(),
            moved: Vec::new(),
        }
    }

    #[test]
    fn only_what_is_there_is_offered_and_a_moved_folder_where_it_is() {
        let dir = TempDir::new("folders");
        let home = dir.path().join("anna");
        let documents = system::PLACES[0].1;
        std::fs::create_dir_all(home.join(documents)).unwrap();
        std::fs::create_dir_all(home.join(system::BROWSERS[0])).unwrap();
        let elsewhere = dir.path().join("photos");
        std::fs::create_dir(&elsewhere).unwrap();
        let mut anna = user(&home);
        anna.moved = vec![
            (FolderKind::Pictures, Some(elsewhere.clone())),
            (FolderKind::Desktop, None),
            // Switched off by naming the home itself.
            (FolderKind::Music, Some(home.clone())),
        ];
        let found = of(&anna);
        let kinds: Vec<_> = found.iter().map(|folder| folder.kind).collect();
        assert_eq!(
            kinds,
            [
                FolderKind::Documents,
                FolderKind::Pictures,
                FolderKind::Browser
            ]
        );
        assert_eq!(found[1].path, paths::to_protocol(&elsewhere).unwrap());
        assert!(found.iter().all(|folder| folder.user == "anna"));
    }

    /// A link: on Windows a junction, which needs no right of its own.
    fn link(from: &Path, to: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, from).unwrap();
        #[cfg(windows)]
        {
            let plain = |path: &Path| {
                let text = path.to_str().unwrap();
                text.trim_start_matches(r"\\?\").to_owned()
            };
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J", &plain(from), &plain(to)])
                .output()
                .unwrap();
            assert!(made.status.success());
        }
    }

    /// Asking behind a link may sign the computer in to a server somewhere.
    #[test]
    fn nothing_is_looked_at_behind_a_link() {
        let dir = TempDir::new("folders-link");
        let home = dir.path().join("anna");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(elsewhere.join("photos")).unwrap();
        link(&home.join("linked"), &elsewhere);
        let mut anna = user(&home);
        anna.moved = vec![(
            FolderKind::Pictures,
            Some(home.join("linked").join("photos")),
        )];
        assert_eq!(of(&anna), []);
    }

    /// What lies behind `..` is not what the parts before it were looked at for.
    #[test]
    fn a_path_that_climbs_is_not_looked_at() {
        let dir = TempDir::new("folders-climb");
        // Without the long form of Windows, whose paths take `..` away as they are put together.
        let home = dir.path().join("anna");
        let home = home.to_str().unwrap().trim_start_matches(r"\\?\");
        let home = PathBuf::from(home);
        std::fs::create_dir_all(home.join("sub")).unwrap();
        std::fs::create_dir_all(home.join("photos")).unwrap();
        let climbing = home.join("sub").join("..").join("photos");
        // Not even asked for.
        assert!(!is_folder(&climbing, &home));
    }

    #[test]
    fn the_caches_of_a_browser_are_left_out_and_nothing_elsewhere() {
        let dir = TempDir::new("folders-cache");
        let browser = dir.path().join(system::BROWSERS[0]);
        std::fs::create_dir_all(&browser).unwrap();
        let found = of(&user(dir.path()));
        let excludes = Excludes::new(&found[0].exclude, platform());
        let hit = |path: String| excludes.matches(paths::file_name(&path), &path);
        let root = &found[0].path;
        assert!(hit(format!("{root}/Cache")));
        assert!(hit(format!("{root}/Default/Code Cache")));
        assert!(!hit(format!("{root}/Default/Bookmarks")));
        assert!(!hit(format!(
            "{}/Cache",
            paths::to_protocol(dir.path()).unwrap()
        )));
    }
}
