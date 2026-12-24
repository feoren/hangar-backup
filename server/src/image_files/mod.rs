//! Partitions, folders and files out of the stored image of a disk or volume.
//!
//! Every byte is untrusted: it comes from a computer that may be damaged or hostile. Reading is
//! blocking work with a limit for time, memory, depth and number of names, away from the threads
//! that answer requests. What cannot be read is named so, never delivered as something else.

mod blocks;
mod folder;
mod ntfs;
mod quiet;
#[cfg(test)]
mod tests;
mod volume;

use std::cmp::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hangar_backup_disk::{Layout, LayoutError, ReadAt as _};
use hangar_backup_protocol::disk::{
    ImageEntries, ImageEntry, ImageEntryKind, ImagePartition, ImagePartitions, ImageUnreadable,
    MAX_IMAGE_ENTRIES,
};
use hangar_backup_protocol::{fold_letter, MAX_PATH_BYTES};
use tokio::runtime::Handle;
use tokio::sync::Semaphore;

pub use self::blocks::Disk;
use self::blocks::Stored;
pub use self::blocks::{Failure, Watch};
pub use self::folder::{Name, Names};
pub use self::ntfs::{Content, Node, NodeKind, MAX_NAMES_BYTES};
use self::ntfs::{Fault, FileSystem, ROOT};
use self::volume::Volume;
use crate::app::App;
use crate::store::StoreError;

/// Folders being listed at the same time; more wait. The largest ones take 110 MiB.
const MAX_QUESTIONS: usize = 1;
/// Files sent at the same time; more get 503.
const MAX_DOWNLOADS: usize = 4;
/// ZIPs share the places of the other ZIPs, but only one of them is of an image: with the largest
/// folders it takes 150 MiB.
const MAX_ZIPS: usize = 1;
/// How long finding something may take, well within the time a request has.
const PATIENCE: Duration = Duration::from_secs(30);
/// Folders within folders.
pub const MAX_DEPTH: usize = 256;
/// Of a volume that is the whole image, which has no table that could number it.
const WHOLE: u32 = 0;
const MS_PER_TICK: u64 = 10_000;
/// Between 1601 and 1970, in the unit of Windows.
const EPOCH_TICKS: i128 = 116_444_736_000_000_000;

#[derive(Debug, thiserror::Error)]
pub enum ImageFileError {
    #[error("this backup holds files, not an image")]
    NotImage,
    #[error("the image has no such partition")]
    NoPartition,
    #[error("the image has no such file or folder")]
    NotFound,
    #[error("the cursor or the path has a form none has")]
    Query,
    #[error("{}", why(.0))]
    Unreadable(ImageUnreadable),
    #[error("this is too large, too deep or takes too long to read out of an image")]
    Limit,
    /// Nobody hears it.
    #[error("whoever asked is gone")]
    Gone,
    #[error(transparent)]
    Store(#[from] StoreError),
}

fn why(reason: &ImageUnreadable) -> &'static str {
    match reason {
        ImageUnreadable::Compressed => "the file is compressed by Windows",
        ImageUnreadable::Encrypted => "the file is encrypted by Windows",
        ImageUnreadable::Link => "this is a link",
        ImageUnreadable::Damaged => "the file system in the image is damaged there",
        ImageUnreadable::Unsupported => "this kind of file or file system cannot be read",
    }
}

/// Limits what reading images takes of the server.
pub struct Places {
    pub questions: Arc<Semaphore>,
    pub downloads: Arc<Semaphore>,
    pub zips: Arc<Semaphore>,
    /// How often a long download asks whether whoever reads it still may.
    pub check_every: Duration,
    /// For one entry of a ZIP, without the content of a file.
    pub patience: Duration,
}

impl Default for Places {
    fn default() -> Self {
        Self {
            questions: Arc::new(Semaphore::new(MAX_QUESTIONS)),
            downloads: Arc::new(Semaphore::new(MAX_DOWNLOADS)),
            zips: Arc::new(Semaphore::new(MAX_ZIPS)),
            check_every: Duration::from_secs(3),
            patience: PATIENCE,
        }
    }
}

/// Whether the snapshot is an image, before anything of it is read.
pub async fn check(app: &App, snapshot: i64) -> Result<(), ImageFileError> {
    match app.store.is_image(snapshot).await? {
        true => Ok(()),
        false => Err(ImageFileError::NotImage),
    }
}

/// Opens the image. Only for a thread that may block. Reading ends with the server, and as soon as
/// `watch` says so.
pub fn open(
    app: Arc<App>,
    runtime: Handle,
    snapshot: i64,
    mut watch: Watch,
) -> Result<Disk, ImageFileError> {
    let stopping = app.stopping.subscribe();
    let blocks = Stored::open(app, runtime, snapshot)?;
    let disk = Disk::new(Box::new(blocks), Some(Instant::now() + PATIENCE));
    Ok(disk.watched_by(Box::new(move || match *stopping.borrow() {
        true => Some(Failure::Store(StoreError::Stopping)),
        false => watch(),
    })))
}

/// Answers a question on a thread of its own.
pub async fn ask<T: Send + 'static>(
    app: &Arc<App>,
    snapshot: i64,
    question: impl FnOnce(Disk) -> Result<T, ImageFileError> + Send + 'static,
) -> Result<T, ImageFileError> {
    check(app, snapshot).await?;
    let place = app.image_files.questions.clone().acquire_owned().await;
    let (owned, runtime) = (app.clone(), Handle::current());
    // Dropped with this future, when the browser goes.
    let waiting = Arc::new(());
    let gone = Arc::downgrade(&waiting);
    let answer = tokio::task::spawn_blocking(move || {
        // Kept until the thread is done, also when nobody waits for the answer any more.
        let _place = place;
        let watch = move || (gone.strong_count() == 0).then_some(Failure::Gone);
        question(open(owned, runtime, snapshot, Box::new(watch))?)
    });
    // It panicked over what the image holds.
    let damaged = ImageFileError::Unreadable(ImageUnreadable::Damaged);
    let answer = answer.await.unwrap_or(Err(damaged));
    drop(waiting);
    answer
}

struct Place {
    number: u32,
    offset: u64,
    len: u64,
}

fn places(disk: &mut Disk) -> Result<Vec<Place>, ImageFileError> {
    let layout = match Layout::read(disk) {
        Ok(layout) => layout,
        Err(error) => {
            let fault = match error {
                LayoutError::Read(_) => Fault::Read,
                _ => Fault::Unreadable(ImageUnreadable::Damaged),
            };
            return Err(explain(disk, fault));
        }
    };
    let Some(layout) = layout else {
        let len = disk.len();
        return Ok(vec![Place {
            number: WHOLE,
            offset: 0,
            len,
        }]);
    };
    let places = layout.partitions.iter().map(|partition| Place {
        number: partition.number,
        offset: partition.offset,
        len: partition.len,
    });
    Ok(places.collect())
}

fn explain(disk: &mut Disk, fault: Fault) -> ImageFileError {
    match disk.take_failure() {
        Some(Failure::Store(error)) => return error.into(),
        Some(Failure::Late) => return ImageFileError::Limit,
        Some(Failure::Gone) => return ImageFileError::Gone,
        None => {}
    }
    match fault {
        Fault::Read => ImageFileError::Unreadable(ImageUnreadable::Damaged),
        Fault::NotFound => ImageFileError::NotFound,
        Fault::Unreadable(why) => ImageFileError::Unreadable(why),
        Fault::Limit => ImageFileError::Limit,
    }
}

pub fn partitions(mut disk: Disk) -> Result<ImagePartitions, ImageFileError> {
    let mut partitions = Vec::new();
    for place in places(&mut disk)? {
        let mut volume = Volume::new(disk, place.offset, place.len);
        let file_system = file_system(&mut volume);
        let (label, readable);
        (disk, label, readable) = match FileSystem::open(volume) {
            Ok(mut system) => {
                let label = system.label();
                (system.into_disk(), label, true)
            }
            Err(refused) => (refused.0.disk, None, false),
        };
        // Damage of one file system is that of one partition, not reading on is that of all.
        if disk.has_failed() {
            return Err(explain(&mut disk, Fault::Read));
        }
        partitions.push(ImagePartition {
            number: place.number,
            bytes: place.len,
            file_system: file_system.map(str::to_owned),
            label,
            readable,
        });
    }
    Ok(ImagePartitions { partitions })
}

/// What the first bytes say, `None` for what is not known here.
fn file_system(volume: &mut Volume) -> Option<&'static str> {
    // Where, what stands there, and the name.
    const SIGNS: [(u64, &[u8], &str); 11] = [
        (3, b"NTFS    ", "NTFS"),
        (3, b"EXFAT   ", "exFAT"),
        (3, b"ReFS\0\0\0\0", "ReFS"),
        (3, b"-FVE-FS-", "BitLocker"),
        (82, b"FAT32   ", "FAT32"),
        (54, b"FAT16   ", "FAT16"),
        (54, b"FAT12   ", "FAT12"),
        (0, b"LUKS\xba\xbe", "LUKS"),
        (0, b"XFSB", "XFS"),
        (1080, b"\x53\xef", "ext4"),
        (0x1_0040, b"_BHRfS_M", "Btrfs"),
    ];
    SIGNS.iter().find_map(|(at, sign, name)| {
        let mut bytes = [0; 8];
        let bytes = &mut bytes[..sign.len()];
        volume.read_into(*at, bytes).ok()?;
        (bytes == *sign).then_some(*name)
    })
}

/// The files of one partition.
pub struct Files(FileSystem);

/// A folder or file that was found.
pub struct Found {
    /// The last name of the path; empty for the root.
    pub name: String,
    pub number: u64,
    pub sequence: u16,
}

impl Files {
    pub fn open(mut disk: Disk, partition: u32) -> Result<Self, ImageFileError> {
        let place = places(&mut disk)?
            .into_iter()
            .find(|place| place.number == partition)
            .ok_or(ImageFileError::NoPartition)?;
        match FileSystem::open(Volume::new(disk, place.offset, place.len)) {
            Ok(system) => Ok(Self(system)),
            Err(refused) => {
                let (mut volume, fault) = *refused;
                Err(explain(&mut volume.disk, fault))
            }
        }
    }

    fn explain(&mut self, fault: Fault) -> ImageFileError {
        explain(&mut self.0.volume().disk, fault)
    }

    /// How long what is read next may take. Without it reading ends only when whoever asked is gone.
    pub fn give(&mut self, time: Option<Duration>) {
        let deadline = time.map(|time| Instant::now() + time);
        self.0.volume().disk.set_deadline(deadline);
    }

    /// Names in a path are separated by `/` and have to be written as the folder has them.
    pub fn find(&mut self, path: &str) -> Result<Found, ImageFileError> {
        if path.len() > MAX_PATH_BYTES {
            return Err(ImageFileError::Query);
        }
        let mut found = Found {
            name: String::new(),
            number: ROOT,
            sequence: 0,
        };
        let names = path.split('/').filter(|name| !name.is_empty());
        for (depth, name) in names.enumerate() {
            if depth >= MAX_DEPTH {
                return Err(ImageFileError::Limit);
            }
            // A link is never followed: its record is one of a folder, too.
            if depth > 0 && !matches!(self.node(&found)?.kind, NodeKind::Folder) {
                return Err(ImageFileError::NotFound);
            }
            let names = self.names(&found, MAX_NAMES_BYTES)?.names;
            let next = names.into_iter().find(|its| *its.name == *name);
            let next = next.ok_or(ImageFileError::NotFound)?;
            found = Found {
                name: next.name.into(),
                number: next.number,
                sequence: next.sequence,
            };
        }
        Ok(found)
    }

    pub fn node(&mut self, of: &Found) -> Result<Node, ImageFileError> {
        let node = self.0.node(of.number, of.sequence);
        node.map_err(|fault| self.explain(fault))
    }

    /// In `most` bytes of memory.
    pub fn names(&mut self, of: &Found, most: usize) -> Result<Names, ImageFileError> {
        let names = self.0.names(of.number, of.sequence, most);
        names.map_err(|fault| self.explain(fault))
    }

    /// A folder's names, when it is one and no link.
    pub fn folder(&mut self, of: &Found) -> Result<Names, ImageFileError> {
        match self.node(of)?.kind {
            NodeKind::Folder => self.names(of, MAX_NAMES_BYTES),
            NodeKind::Link => Err(ImageFileError::Unreadable(ImageUnreadable::Link)),
            NodeKind::File { .. } => Err(ImageFileError::NotFound),
        }
    }

    pub fn read(
        &mut self,
        content: &Content,
        at: u64,
        out: &mut [u8],
    ) -> Result<(), ImageFileError> {
        let read = self.0.read(content, at, out);
        read.map_err(|fault| self.explain(fault))
    }

    /// Looks at an entry of a folder. The inner error is about this entry alone.
    pub fn look(&mut self, name: &Name) -> Result<Result<Node, ImageUnreadable>, ImageFileError> {
        match self.0.node(name.number, name.sequence) {
            Ok(node) => Ok(Ok(node)),
            Err(fault) if self.0.volume().disk.has_failed() => Err(self.explain(fault)),
            Err(Fault::Unreadable(why)) => Ok(Err(why)),
            Err(Fault::Limit) => Ok(Err(ImageUnreadable::Unsupported)),
            Err(Fault::Read | Fault::NotFound) => Ok(Err(ImageUnreadable::Damaged)),
        }
    }

    pub fn entries(
        &mut self,
        path: &str,
        cursor: Option<&str>,
    ) -> Result<ImageEntries, ImageFileError> {
        // An image never changes, so a place in the sorted folder stays the same.
        let begin: usize = match cursor {
            Some(cursor) => cursor.parse().map_err(|_| ImageFileError::Query)?,
            None => 0,
        };
        let folder = self.find(path)?;
        let mut names = self.folder(&folder)?.names;
        names.sort_unstable_by(in_order);
        let end = names.len().min(begin.saturating_add(MAX_IMAGE_ENTRIES));
        let page = names.get(begin..end).ok_or(ImageFileError::Query)?;
        let next = (end < names.len()).then(|| end.to_string());
        // Read in the order of the file table, not of the names.
        let mut order: Vec<usize> = (0..page.len()).collect();
        order.sort_by_key(|at| page[*at].number);
        let mut entries: Vec<(usize, ImageEntry)> = Vec::with_capacity(page.len());
        for at in order {
            let node = self.look(&page[at])?;
            entries.push((at, entry(&page[at], node)));
        }
        entries.sort_by_key(|(at, _)| *at);
        Ok(ImageEntries {
            entries: entries.into_iter().map(|(_, entry)| entry).collect(),
            next,
        })
    }
}

/// Folders first, then without case. Nothing is copied: there may be half a million names. The record
/// decides between equal ones, or a page could have what an earlier one had.
fn in_order(one: &Name, other: &Name) -> Ordering {
    let kind = other.is_folder.cmp(&one.is_folder);
    let folded = one.name.chars().map(fold_letter);
    kind.then_with(|| folded.cmp(other.name.chars().map(fold_letter)))
        .then_with(|| one.name.cmp(&other.name))
        .then_with(|| (one.number, one.sequence).cmp(&(other.number, other.sequence)))
}

fn entry(name: &Name, node: Result<Node, ImageUnreadable>) -> ImageEntry {
    let modified_ms = node.as_ref().ok().map(|node| modified_ms(node.modified));
    let (kind, size, unreadable) = match node.map(|node| node.kind) {
        Ok(NodeKind::Folder) => (ImageEntryKind::Folder, None, None),
        Ok(NodeKind::Link) => (ImageEntryKind::Link, None, Some(ImageUnreadable::Link)),
        Ok(NodeKind::File { bytes, content, .. }) => {
            (ImageEntryKind::File, Some(bytes), content.err())
        }
        Err(why) => match name.is_folder {
            true => (ImageEntryKind::Folder, None, Some(why)),
            false => (ImageEntryKind::File, None, Some(why)),
        },
    };
    ImageEntry {
        name: name.name.to_string(),
        kind,
        size,
        modified_ms,
        unreadable,
    }
}

fn modified_ms(ticks: u64) -> i64 {
    let ms = (i128::from(ticks) - EPOCH_TICKS).div_euclid(i128::from(MS_PER_TICK));
    ms.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

/// For the ZIP. Of a time beyond the year 2262 the last one that can be said.
pub fn modified_ns(ticks: u64) -> i64 {
    let ns = (i128::from(ticks) - EPOCH_TICKS) * 100;
    ns.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}
