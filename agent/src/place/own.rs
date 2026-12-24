//! The agent's own folders and files, which no restore writes to: a server that was taken over could
//! put a program into the hook folder, its own address into the access file, or another program in
//! the place of the agent. A folder is known by what it is and not by how its path is written, so
//! another case, a short name, a link or a share on the way change nothing.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Device and file number.
pub type Id = (u64, u64);

/// More folders than the agent's own ever hold.
const MAX_FOLDERS: usize = 100_000;

/// Where the agent's own things lie.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// With everything below them.
    pub folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Own {
    folders: HashSet<Id>,
    /// Where the system says they lie, for a drive that gives no numbers.
    #[cfg(windows)]
    real: Vec<PathBuf>,
    /// Names that are not used in a folder, in small letters: also what is not there yet.
    names: HashSet<(Id, String)>,
    /// Volumes on which not every folder of the agent could be told: there any folder may be one.
    unsure: HashSet<u64>,
}

impl Own {
    pub fn new(places: &Places) -> Self {
        Self::with_room_for(places, MAX_FOLDERS)
    }

    fn with_room_for(places: &Places, most: usize) -> Self {
        let mut own = Self::default();
        for folder in &places.folders {
            own.keep_name(folder);
            own.keep_tree(folder, most);
        }
        for file in &places.files {
            own.keep_name(file);
        }
        own
    }

    fn keep_name(&mut self, path: &Path) {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        if let Some(id) = id_at(parent) {
            self.names
                .insert((id, name.to_string_lossy().to_lowercase()));
        }
    }

    /// Every folder by itself: a share or a mount may begin in the middle.
    fn keep_tree(&mut self, top: &Path, most: usize) {
        let mut ahead = vec![top.to_owned()];
        while let Some(folder) = ahead.pop() {
            if self.folders.len() >= most {
                self.lose_track(top);
                return;
            }
            let id = match identity(&folder) {
                Ok(Some(id)) => id,
                // A drive without numbers, see `holds` and the names.
                Ok(None) => continue,
                Err(error) => {
                    if !closed_or_gone(&error) {
                        self.lose_track(top);
                    }
                    continue;
                }
            };
            self.folders.insert(id);
            #[cfg(windows)]
            if let Ok(real) = real_at(&folder) {
                self.real.push(real);
            }
            // Restored copies, many and nothing to protect below the folder itself.
            if folder.file_name().is_some_and(|name| name == "trial") {
                continue;
            }
            let entries = match fs::read_dir(&folder) {
                Ok(entries) => entries,
                Err(error) => {
                    if !closed_or_gone(&error) {
                        self.lose_track(top);
                    }
                    continue;
                }
            };
            let below = entries.flatten();
            let below = below.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
            ahead.extend(below.map(|entry| entry.path()));
        }
    }

    /// What is left of the protection of a tree that could not be told: its whole volume.
    fn lose_track(&mut self, top: &Path) {
        if let Some(id) = top.ancestors().find_map(id_at) {
            self.unsure.insert(id.0);
        }
    }

    /// Also any folder of a volume on which the agent's own could not all be told.
    pub fn is_folder(&self, id: Option<Id>) -> bool {
        id.is_some_and(|id| self.folders.contains(&id) || self.unsure.contains(&id.0))
    }

    /// Whether what the system says of a folder's place lies in one of the agent's.
    #[cfg(windows)]
    pub fn holds(&self, real: Option<&Path>) -> bool {
        real.is_some_and(|real| self.real.iter().any(|own| real.starts_with(own)))
    }

    pub fn is_name(&self, folder: Option<Id>, name: &str) -> bool {
        // Nothing is asked of the system when there is nothing to keep out.
        folder.is_some_and(|id| self.names.contains(&(id, name.to_lowercase())))
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.names.is_empty() && self.unsure.is_empty()
    }
}

/// Gone meanwhile, or closed to this program, which then cannot write there either.
fn closed_or_gone(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::PermissionDenied
    )
}

/// `None` where the drive gives no numbers.
#[cfg(unix)]
fn identity(folder: &Path) -> std::io::Result<Option<Id>> {
    use std::os::unix::fs::MetadataExt as _;
    fs::metadata(folder).map(|meta| Some((meta.dev(), meta.ino())))
}

#[cfg(windows)]
fn identity(folder: &Path) -> std::io::Result<Option<Id>> {
    open(folder).map(|file| id_of(&file))
}

pub fn id_at(folder: &Path) -> Option<Id> {
    identity(folder).ok().flatten()
}

#[cfg(windows)]
fn open(folder: &Path) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
    };
    fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
}

#[cfg(windows)]
fn real_at(folder: &Path) -> std::io::Result<PathBuf> {
    crate::real::real_path(&open(folder)?)
}

#[cfg(windows)]
pub fn id_of(file: &fs::File) -> Option<Id> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: an all-zero structure is a valid value of it.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open for as long as `file` lives, and the call writes into `info`.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return None;
    }
    let number = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    // Zero: the drive gives no numbers, and all its folders would be the same.
    (number != 0).then_some((u64::from(info.dwVolumeSerialNumber), number))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// More folders than are kept count of: the protection must not end there without a word.
    #[test]
    fn a_tree_that_cannot_be_told_whole_takes_its_volume_along() {
        let dir = TempDir::new("own-unsure");
        let agent = dir.path().join("agent");
        for folder in ["agent/a", "agent/b", "agent/c", "other"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let places = Places {
            folders: vec![agent],
            files: Vec::new(),
        };
        let other = id_at(&dir.path().join("other"));
        assert!(!Own::new(&places).is_folder(other));
        assert!(Own::with_room_for(&places, 2).is_folder(other));
    }
}
