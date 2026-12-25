//! What no backup reads: the files the agent writes into its folders, which hold the token of the
//! device and what the agent noted. A backup of a whole drive would otherwise hand the token to
//! whoever may download from it. They are told by their names in those folders; everything else
//! there is backed up, the agent's folder may be one of the operator's own. The folders are known by
//! what they are and not by how their path is written, like [`super::Own`].

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::own::{id_at, Id};
use crate::{folders, hooks};

/// Every file the agent writes into its folders. A test goes through the sources for names that
/// are missing here.
const FILES: [&str; 18] = [
    "access.json",
    "after.json",
    "agent.lock",
    "agent.log",
    "agent.sock",
    "board.json",
    "connected.json",
    "disks.json",
    "journal.json",
    "later.json",
    "pause.json",
    "programs.json",
    "route.json",
    "running.json",
    "schedule.json",
    "server.json",
    "status.json",
    "update.json",
];
/// What a file is called while it is written, and the one before it.
const VERSIONS: [&str; 3] = [".tmp", ".new", ".old"];
/// Its restored files are copies of what the server has; they are not looked through.
const NOT_LOOKED_INTO: &str = "trial";
/// Where the ready programs put what they export for the backup.
const EXPORTS: &str = "export";

fn plain(name: &str) -> String {
    match cfg!(windows) {
        true => name.to_ascii_lowercase(),
        false => name.to_owned(),
    }
}

/// Whether a file of this name in one of the agent's folders is the agent's.
pub fn own_file(name: &str) -> bool {
    let name = plain(name);
    let mut name = name.as_str();
    while let Some(shorter) = VERSIONS.iter().find_map(|end| name.strip_suffix(end)) {
        name = shorter;
    }
    FILES.contains(&name)
}

/// The same for a folder: the trials, and the copies made of the registry of a user.
pub fn own_folder(name: &str) -> bool {
    let name = plain(name);
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let copy = name.strip_prefix(folders::COPY_PREFIX);
    let copy = copy.and_then(|rest| rest.split_once('-'));
    name == NOT_LOOKED_INTO || copy.is_some_and(|(process, next)| number(process) && number(next))
}

/// Whether `dir` holds anything the agent did not put there, as far as it can be listed.
pub fn holds_other_files(dir: &Path) -> bool {
    let listed = fs::read_dir(dir).into_iter().flatten().flatten();
    listed.into_iter().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let known = match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            true => own_folder(&name) || hooks_folder(&name) || plain(&name) == EXPORTS,
            false => own_file(&name) || name == ".DS_Store",
        };
        !known
    })
}

#[derive(Debug, Default)]
pub struct Private {
    /// The agent's folders themselves: in them the agent's names are left out.
    tops: HashSet<Id>,
    /// Its own folders in them, for a share or a mount that begins in one.
    inside: HashSet<Id>,
    /// Its files, for another name somewhere else.
    files: HashSet<Id>,
    /// The sizes of those files: Windows has to open a file to tell which it is.
    sizes: HashSet<u64>,
}

impl Private {
    /// An error when what is in one of the folders cannot be told: a run that cannot keep the
    /// token out must not be made.
    pub fn new(folders: &[PathBuf]) -> io::Result<Self> {
        let mut private = Self::default();
        for top in folders {
            // Before it is listed: an agent run by hand may not list the folder of the installed
            // one, which is left out all the same. A drive without numbers gives none, and no
            // other name to be found by either.
            private.tops.extend(id_at(top));
            let listed = match fs::read_dir(top) {
                Ok(listed) => listed,
                Err(error) if unread(&error) => continue,
                Err(error) => return Err(error),
            };
            let mut ahead = Vec::new();
            for entry in listed {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let own = match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    true => own_folder(&name),
                    false => own_file(&name),
                };
                if own {
                    ahead.push(entry);
                }
            }
            while let Some(entry) = ahead.pop() {
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    private.inside.extend(id_at(&path));
                    if plain(&entry.file_name().to_string_lossy()) == NOT_LOOKED_INTO {
                        continue;
                    }
                    match fs::read_dir(&path) {
                        Ok(below) => {
                            for entry in below {
                                ahead.push(entry?);
                            }
                        }
                        Err(error) if unread(&error) => {}
                        Err(error) => return Err(error),
                    }
                } else if kind.is_file() {
                    if let (Some(id), Ok(meta)) = (id_at(&path), entry.metadata()) {
                        private.files.insert(id);
                        private.sizes.insert(meta.len());
                    }
                }
            }
        }
        Ok(private)
    }

    pub fn is_top(&self, id: Option<Id>) -> bool {
        id.is_some_and(|id| self.tops.contains(&id))
    }

    pub fn is_folder_inside(&self, id: Option<Id>) -> bool {
        id.is_some_and(|id| self.inside.contains(&id))
    }

    /// Whether a file of this size can be one of them at all.
    pub fn may_be_file(&self, size: u64) -> bool {
        self.sizes.contains(&size)
    }

    pub fn is_file(&self, id: Option<Id>) -> bool {
        id.is_some_and(|id| self.files.contains(&id))
    }

    pub fn is_empty(&self) -> bool {
        self.tops.is_empty()
    }
}

/// Gone, or closed to this program, which then reads nothing of it either.
fn unread(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}

/// The folder of the operator's scripts inside the agent's.
pub fn hooks_folder(name: &str) -> bool {
    match cfg!(windows) {
        true => name.eq_ignore_ascii_case(hooks::FOLDER),
        false => name == hooks::FOLDER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn the_agents_names_and_their_versions_and_nothing_else() {
        for name in [
            "access.json",
            "access.json.tmp",
            "agent.log.old",
            "status.json.tmp",
        ] {
            assert!(own_file(name), "{name}");
        }
        for name in [
            "access.json.bak",
            "thesis.docx",
            "my-access.json",
            "json.tmp",
        ] {
            assert!(!own_file(name), "{name}");
        }
        assert!(own_folder("trial") && own_folder("hive-12-0"));
        assert!(!own_folder("hive-data") && !own_folder("hooks") && !own_folder("trials"));
    }

    #[test]
    fn a_folder_with_somebody_elses_files_is_told_apart() {
        let dir = TempDir::new("private-other");
        for folder in ["hooks", "export", "trial"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        fs::write(dir.path().join("access.json"), "x").unwrap();
        assert!(!holds_other_files(dir.path()));
        fs::write(dir.path().join("thesis.docx"), "x").unwrap();
        assert!(holds_other_files(dir.path()));
    }

    /// A new file of the agent with a name that is missing in [`FILES`] would be backed up.
    #[test]
    fn every_name_of_a_file_in_the_sources_is_listed() {
        // Of the rescue stick, which keeps nothing in an agent's folder.
        const ELSEWHERE: [&str; 1] = ["session.json"];
        let mut ahead = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut found = 0;
        while let Some(path) = ahead.pop() {
            if path.is_dir() {
                ahead.extend(
                    fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            if !name.ends_with(".rs") || name == "tests.rs" || name.starts_with("testutil") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap().replace('\r', "");
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
            for literal in code.split('"').skip(1).step_by(1) {
                let ends = [".json", ".lock", ".log", ".sock"];
                let file = ends.iter().any(|end| literal.ends_with(end))
                    && literal
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || b".-_".contains(&byte))
                    && !literal.starts_with('.');
                if file && !ELSEWHERE.contains(&literal) {
                    assert!(own_file(literal), "{literal} in {}", path.display());
                    found += 1;
                }
            }
        }
        assert!(found > 10, "{found}");
    }
}
