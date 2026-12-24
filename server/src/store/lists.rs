//! What a run has sent so far, checked while it comes in.

use hangar_backup_protocol::agent::Platform;
use hangar_backup_protocol::image::{total_blocks, ImagePage, ImagePart};
use hangar_backup_protocol::{compare_paths, is_below, Entry, EntryKind};

use super::error::StoreError;

/// The block list of a running image so far: the parts the first page named, and where the next
/// page has to begin.
#[derive(Default)]
pub(super) struct ImageList {
    pub(super) parts: Option<Vec<ImagePart>>,
    pub(super) next_block: u64,
}

impl ImageList {
    /// Every page names the same parts, and a new one begins where the last one ended. One that
    /// comes again was checked the first time.
    pub(super) fn check(&self, page: &ImagePage, new: bool) -> Result<(), StoreError> {
        if self
            .parts
            .as_ref()
            .is_some_and(|parts| *parts != page.parts)
        {
            return Err(StoreError::Order);
        }
        if new && page.first != self.next_block {
            return Err(StoreError::Order);
        }
        Ok(())
    }

    /// Whether the pages cover the whole image.
    pub(super) fn complete(&self) -> bool {
        let total = self.parts.as_deref().and_then(total_blocks);
        total == Some(self.next_block)
    }
}

/// The file list of a running run so far. Whoever restores relies on its order: a folder comes
/// before what is in it, and nothing twice.
pub(super) struct RunList {
    pub(super) job: i64,
    pub(super) device: i64,
    /// When something of the files came last, or was asked for.
    pub(super) data_ms: i64,
    /// What the job backs up; the list has nothing outside.
    pub(super) paths: Vec<String>,
    pub(super) platform: Platform,
    pub(super) next_page: u32,
    pub(super) last: Option<Listed>,
    /// Set when the job backs up an image: its pages are block lists.
    pub(super) image: Option<ImageList>,
}

#[derive(Clone)]
pub(super) struct Listed {
    path: String,
    folder: bool,
    /// The folders it lies in, as far as they are listed, and itself when it is one: how long the path
    /// of each is, which `path` begins with. All of them in full would be hundreds of megabytes when
    /// thousands lie in each other.
    open: Vec<usize>,
}

impl RunList {
    /// Checks a page and returns its last entry.
    pub(super) fn check(&self, page: u32, entries: &[Entry]) -> Result<Option<Listed>, StoreError> {
        // A page that comes again was checked against the one before it the first time.
        let known = page == self.next_page;
        let last = self.last.as_ref().filter(|_| known);
        let mut before = last.map(|last| (last.path.as_str(), last.folder));
        let mut open = last.map(|last| last.open.clone()).unwrap_or_default();
        for entry in entries {
            let path = with_upper_drive(&entry.path);
            let in_job = |root: &String| path == *root || is_below(&path, root);
            if !self.paths.iter().any(in_job) {
                return Err(StoreError::Order);
            }
            if let Some((before, folder)) = before {
                if compare_paths(before, &entry.path).is_ge()
                    || (!folder && is_below(&entry.path, before))
                {
                    return Err(StoreError::Order);
                }
                while open
                    .pop_if(|len| !is_below(&entry.path, &before[..*len]))
                    .is_some()
                {}
            }
            // Only what the job names itself may stand without its folder. A restore would have to
            // guess what the folder was, or find something else in its place.
            let listed = open
                .last()
                .is_some_and(|len| is_in(&entry.path, &entry.path[..*len]));
            if known && !listed && !self.paths.contains(&path) {
                return Err(StoreError::Order);
            }
            let folder = entry.kind == EntryKind::Directory;
            if folder {
                open.push(entry.path.len());
            }
            before = Some((&entry.path, folder));
        }
        Ok(before.map(|(path, folder)| Listed {
            path: path.to_owned(),
            folder,
            open,
        }))
    }
}

/// Whether `path`, which is below `folder`, lies directly in it.
fn is_in(path: &str, folder: &str) -> bool {
    let folder = folder.strip_suffix('/').unwrap_or(folder);
    !path[folder.len() + 1..].contains('/')
}

/// The agent writes drives in upper case, whatever the job says.
pub(super) fn with_upper_drive(path: &str) -> String {
    let mut path = path.to_owned();
    if path.as_bytes().get(1) == Some(&b':') {
        path[..1].make_ascii_uppercase();
    }
    path
}
