//! What no backup reads: the agent's own folders, which hold the token of the device and what the
//! agent noted. A backup of a whole drive would otherwise hand the token to whoever may download
//! from it. The hooks of the operator are backed up. Like [`super::Own`], everything is known by
//! what it is and not by how its path is written.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use super::own::{id_at, Id};
use crate::hooks;

/// Its restored files are copies of what the server has; they are not looked through.
const NOT_LOOKED_INTO: &str = "trial";

#[derive(Debug, Default)]
pub struct Private {
    /// The agent's folders themselves: of what they hold, only the hooks are read.
    tops: HashSet<Id>,
    /// The folders below them, for a share or a mount that begins in the middle.
    inside: HashSet<Id>,
    /// The files in them, for another name somewhere else.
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
                if !hooks_folder(&entry.file_name().to_string_lossy()) {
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
                    if entry.file_name() == NOT_LOOKED_INTO {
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
