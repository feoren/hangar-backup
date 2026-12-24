//! Reading one file into chunks.

use crate::shared::Said;
use hangar_backup_protocol::reason;
use std::cell::Cell;
use std::fs::{File, Metadata};
use std::io::{self, Read as _};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use fastcdc::v2020::{Normalization, StreamCDC};
use hangar_backup_protocol::agent::MAX_FILE_CHUNKS;
use hangar_backup_protocol::{
    ChunkId, ChunkRef, MAX_CHUNK_BYTES, MIN_CHUNK_BYTES, TARGET_CHUNK_BYTES,
};

use crate::changed;
use crate::numbers::Numbers;
use crate::walk::Stopped;
use crate::within::Within;

/// Reads again when the file changed while it was read, this often before the last read stays.
const ATTEMPTS: u32 = 3;

/// Device and inode: what tells a file or folder from another one of the same name. Windows has
/// no such pair without `unsafe`, so there it is `None`. Where the file system makes its numbers up
/// ([`Numbers::Unreliable`]) the inode is 0 and only the device is left, so that the same file is
/// never taken for another because it was given a new number.
pub type FileId = (u64, u64);

pub fn file_id(meta: &Metadata, numbers: Numbers) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        #[cfg(feature = "test-hooks")]
        let shift = crate::testing::shift();
        #[cfg(not(feature = "test-hooks"))]
        let shift = 0;
        Some(id_of(meta.dev(), meta.ino().wrapping_add(shift), numbers))
    }
    #[cfg(not(unix))]
    {
        let _ = (meta, numbers);
        None
    }
}

#[cfg(unix)]
/// The identity of a device and inode as the file system lets it count.
pub fn id_of(device: u64, inode: u64, numbers: Numbers) -> FileId {
    match numbers {
        Numbers::Lasting => (device, inode),
        Numbers::Unreliable => (device, 0),
    }
}

/// What the entry says about owner and permissions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Attrs {
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub readonly: bool,
    pub hidden: bool,
    pub system: bool,
}

impl Attrs {
    pub fn of(meta: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            Self {
                mode: Some(meta.permissions().mode() & 0o7777),
                uid: Some(meta.uid()),
                gid: Some(meta.gid()),
                ..Self::default()
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let attributes = meta.file_attributes();
            Self {
                readonly: attributes & 0x1 != 0,
                hidden: attributes & 0x2 != 0,
                system: attributes & 0x4 != 0,
                ..Self::default()
            }
        }
    }
}

/// Windows tells a link to a folder (also a junction) from one to a file by an attribute of the
/// link itself.
pub fn is_folder_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x10 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

pub struct FileRead {
    /// The sum of the chunks.
    pub size: u64,
    pub chunks: Vec<ChunkRef>,
    /// Taken when the file was opened: a change after that shows in the next run.
    pub modified_ns: i64,
    /// See [`changed::of_file`].
    pub changed_ns: Option<i64>,
    pub opened: SystemTime,
    pub attrs: Attrs,
    /// Size or time still changed after the last attempt.
    pub changed: bool,
}

/// Where a file is opened from: the disk itself, or a shadow copy of it.
pub trait Open {
    fn open(&self, path: &Path) -> Result<File, Failure>;

    /// What the file system of an opened file promises about its numbers. Only Unix has any
    /// file numbers to doubt.
    fn numbers(&self, _file: &File, _meta: &Metadata) -> Numbers {
        Numbers::Lasting
    }

    /// Whether the change time of an opened file can be relied on, see [`Within`].
    fn keeps_change_time(&self, _file: &File, _meta: &Metadata) -> bool {
        true
    }
}

impl Open for Within {
    fn open(&self, path: &Path) -> Result<File, Failure> {
        Within::open(self, path)
    }

    fn numbers(&self, file: &File, meta: &Metadata) -> Numbers {
        self.numbers_of(file, meta)
    }

    fn keeps_change_time(&self, file: &File, meta: &Metadata) -> bool {
        self.keeps_change_time_of(file, meta)
    }
}

pub enum Outcome {
    Read(FileRead),
    /// Another program holds the file, or a range of it, and does not share it: the open failed, or
    /// a read met the lock after some chunks were read. Only Windows has files like that, and a
    /// shadow copy may still have them. `counted` is what `on_read` was told, which a second read
    /// would tell again; the caller takes it back.
    Locked {
        counted: u64,
    },
    /// Not there when it was opened; whether that is a deletion or a lost drive is for the
    /// caller to tell.
    Gone,
    /// Something else lay at the path when it was opened than when the walk looked at it. The
    /// caller looks again before it gives up, see [`Failure::Swapped`].
    Swapped,
    TooManyChunks,
    Failed(Said),
}

/// Cuts `path` with the server's seed. `emit` gets each chunk with its id, in file order;
/// `on_read` every chunk's length as soon as it is read. `expected` is what the walk saw at the
/// path (see [`Numbers`] for what it is on a file system with no lasting numbers): another file
/// there now was swapped in, as was one that `within` does not lead to, and the outcome is
/// [`Outcome::Swapped`].
pub fn read_file(
    within: &dyn Open,
    path: &Path,
    expected: Option<FileId>,
    seed: u64,
    emit: &mut dyn FnMut(ChunkId, Vec<u8>) -> Result<(), Stopped>,
    on_read: &dyn Fn(u64),
    halted: &dyn Fn() -> bool,
) -> Result<Outcome, Stopped> {
    let mut attempt = 1;
    let counted = Cell::new(0_u64);
    let count = |bytes| {
        counted.set(counted.get() + bytes);
        on_read(bytes);
    };
    loop {
        let read = match attempt_once(within, path, expected, seed, emit, &count, halted) {
            Ok(read) => read,
            Err(Failure::Stopped) => return Err(Stopped),
            Err(Failure::Gone) if attempt == 1 => return Ok(Outcome::Gone),
            Err(Failure::Gone) => {
                let text = "Disappeared while being read.";
                return Ok(Outcome::Failed(Said::new(reason::FILE_GONE, text)));
            }
            Err(Failure::Swapped) => return Ok(Outcome::Swapped),
            Err(Failure::TooMany) => return Ok(Outcome::TooManyChunks),
            Err(Failure::Io(error)) if is_locked(&error) => {
                return Ok(Outcome::Locked {
                    counted: counted.get(),
                })
            }
            Err(failure) => return Ok(Outcome::Failed(failure.said())),
        };
        if !read.changed || attempt == ATTEMPTS {
            return Ok(Outcome::Read(read));
        }
        attempt += 1;
    }
}

/// Why a file could not be read.
pub enum Failure {
    Stopped,
    Gone,
    TooMany,
    NotRegular,
    Swapped,
    /// Locked, and not in the shadow copy either, which is older than the file.
    #[cfg(windows)]
    NotInShadow,
    /// Locked, and the shadow copy has another file under that name.
    #[cfg(windows)]
    NotTheSame,
    /// On the way to the path of the job, see [`crate::within`].
    StrangeLink,
    /// See [`second_name_of_another`].
    #[cfg(unix)]
    Foreign,
    Io(io::Error),
}

impl Failure {
    /// What a warning says of it.
    pub fn said(&self) -> Said {
        let (code, text) = match self {
            Self::Io(error) => return describe("Cannot be read", error),
            Self::Stopped => (reason::AGENT_STOPPED, "Stopped."),
            Self::Gone => (reason::FILE_GONE, "Cannot be read: not found."),
            Self::TooMany => (
                reason::FILE_TOO_LARGE,
                "The file is too large for one backup.",
            ),
            Self::NotRegular => (reason::LINK_NOT_FOLLOWED, "Is no regular file any more."),
            Self::Swapped => (
                reason::LINK_NOT_FOLLOWED,
                "Replaced by something else while it was opened.",
            ),
            #[cfg(windows)]
            Self::NotInShadow => (
                reason::FILE_IN_USE,
                "In use by another program, and newer than the shadow copy.",
            ),
            #[cfg(windows)]
            Self::NotTheSame => (
                reason::FILE_IN_USE,
                "In use by another program, and not the same file in the shadow copy.",
            ),
            #[cfg(unix)]
            Self::Foreign => return foreign(),
            Self::StrangeLink => (
                reason::LINK_NOT_FOLLOWED,
                "A link on the way there can be changed by others; name the folder it leads to.",
            ),
        };
        Said::new(code, text)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Gone,
            _ => Self::Io(error),
        }
    }
}

impl From<Stopped> for Failure {
    fn from(_: Stopped) -> Self {
        Self::Stopped
    }
}

/// Whether a file with more than one name lies here under a name its owner need not know of: not
/// the folder's owner's file, and not one everybody may read. Without `fs.protected_hardlinks`, and
/// on macOS, a user can give such a name to a file only the system may read, and the agent, which
/// reads as the system, would back it up for them. A folder of the system's own is its business.
#[cfg(any(unix, test))]
pub fn second_name_of_another(
    names: u64,
    file_owner: u32,
    mode: u32,
    folder_owner: u32,
    folder_mode: u32,
) -> bool {
    let by_owner = match folder_owner {
        // In one of the system's that others may write to, as `/tmp`, anybody made the name.
        0 => folder_mode & 0o022 != 0,
        owner => file_owner != owner,
    };
    names > 1 && mode & 0o004 == 0 && by_owner
}

#[cfg(unix)]
pub fn foreign() -> Said {
    let why = "another user's file under a second name";
    let text = format!("Left out: {why} (a hard link), which the folder's owner may not read.");
    Said::about(reason::FILE_UNREADABLE, why, text)
}

/// Opens as `inner` does, and looks at what was opened before anything is read of it.
#[cfg(unix)]
pub struct OwnNames<'a> {
    pub inner: &'a dyn Open,
    pub folder_owner: u32,
    pub folder_mode: u32,
}

#[cfg(unix)]
impl Open for OwnNames<'_> {
    fn open(&self, path: &Path) -> Result<File, Failure> {
        use std::os::unix::fs::MetadataExt as _;
        let file = self.inner.open(path)?;
        let meta = file.metadata()?;
        let folder = (self.folder_owner, self.folder_mode);
        match second_name_of_another(meta.nlink(), meta.uid(), meta.mode(), folder.0, folder.1) {
            true => Err(Failure::Foreign),
            false => Ok(file),
        }
    }

    fn numbers(&self, file: &File, meta: &Metadata) -> Numbers {
        self.inner.numbers(file, meta)
    }

    fn keeps_change_time(&self, file: &File, meta: &Metadata) -> bool {
        self.inner.keeps_change_time(file, meta)
    }
}

fn attempt_once(
    within: &dyn Open,
    path: &Path,
    expected: Option<FileId>,
    seed: u64,
    emit: &mut dyn FnMut(ChunkId, Vec<u8>) -> Result<(), Stopped>,
    on_read: &dyn Fn(u64),
    halted: &dyn Fn() -> bool,
) -> Result<FileRead, Failure> {
    let opened = SystemTime::now();
    #[cfg(feature = "test-hooks")]
    crate::testing::before_open(path);
    let file = within.open(path)?;
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(Failure::NotRegular);
    }
    if expected.is_some() && file_id(&before, within.numbers(&file, &before)) != expected {
        return Err(Failure::Swapped);
    }
    let size = before.len();
    let changed_ns = changed::of_file(&file, &before);
    let stream = StreamCDC::with_level_and_seed(
        (&file).take(size),
        MIN_CHUNK_BYTES as usize,
        TARGET_CHUNK_BYTES as usize,
        MAX_CHUNK_BYTES as usize,
        Normalization::Level1,
        seed,
    );
    let mut chunks = Vec::new();
    let mut total = 0u64;
    for chunk in stream {
        if halted() {
            return Err(Failure::Stopped);
        }
        let chunk = chunk.map_err(io::Error::from)?;
        if chunks.len() >= MAX_FILE_CHUNKS {
            return Err(Failure::TooMany);
        }
        let len = u32::try_from(chunk.length).map_err(|_| io::Error::other("chunk too long"))?;
        let id = ChunkId::of(&chunk.data);
        emit(id, chunk.data)?;
        on_read(u64::from(len));
        chunks.push(ChunkRef { id, len });
        total += u64::from(len);
    }
    let after = file.metadata()?;
    // The second time tells when the first was put back meanwhile.
    let changed = total != size
        || after.len() != size
        || after.modified().ok() != before.modified().ok()
        || changed::of_file(&file, &after) != changed_ns;
    let changed_ns = changed_ns.filter(|_| within.keeps_change_time(&file, &before));
    Ok(FileRead {
        size: total,
        chunks,
        modified_ns: modified_ns(&before),
        changed_ns,
        opened,
        attrs: Attrs::of(&before),
        changed,
    })
}

pub fn modified_ns(meta: &Metadata) -> i64 {
    match meta
        .modified()
        .unwrap_or(UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
    {
        Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_nanos()).unwrap_or(i64::MAX),
    }
}

/// Windows: the file is in use by another program (sharing or lock violation).
fn is_locked(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33))
}

/// A short English reason for a warning. Never the operating system's own text, which is in the
/// system's language and may carry the path.
pub fn describe(what: &str, error: &io::Error) -> Said {
    let reason = match error.kind() {
        io::ErrorKind::PermissionDenied => "access denied",
        io::ErrorKind::NotFound => "not found",
        _ if is_locked(error) => "in use by another program",
        _ => "read error",
    };
    let text = format!("{what}: {reason}.");
    if is_locked(error) {
        return Said::new(reason::FILE_IN_USE, text);
    }
    Said::about(reason::FILE_UNREADABLE, reason, text)
}

/// Windows marks files that only a cloud service holds; reading one would download it.
#[cfg(any(windows, test))]
pub fn cloud_only(attributes: u32) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    attributes & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// A file in the folder a job names.
    fn read_alone(
        path: &Path,
        expected: Option<FileId>,
        seed: u64,
        emit: &mut dyn FnMut(ChunkId, Vec<u8>) -> Result<(), Stopped>,
        on_read: &dyn Fn(u64),
        halted: &dyn Fn() -> bool,
    ) -> Result<Outcome, Stopped> {
        let within = Within::new(path.parent().unwrap()).ok().unwrap();
        read_file(&within, path, expected, seed, emit, on_read, halted)
    }

    fn pseudo(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 33) as u8
            })
            .collect()
    }

    fn cut(path: &Path, seed: u64) -> Vec<ChunkRef> {
        let outcome = read_alone(path, None, seed, &mut |_, _| Ok(()), &|_| (), &|| false)
            .ok()
            .unwrap();
        match outcome {
            Outcome::Read(read) => read.chunks,
            _ => panic!("unreadable"),
        }
    }

    #[test]
    fn the_same_input_is_cut_the_same_and_another_seed_cuts_elsewhere() {
        let dir = TempDir::new("read-cut");
        let file = dir.path().join("a.bin");
        std::fs::write(&file, pseudo(6 * 1024 * 1024, 1)).unwrap();
        let first = cut(&file, 7);
        assert_eq!(first, cut(&file, 7));
        assert!(first.len() >= 2);
        let lens = |chunks: &[ChunkRef]| chunks.iter().map(|c| c.len).collect::<Vec<_>>();
        assert_ne!(lens(&first), lens(&cut(&file, 8)));
        assert!(first
            .iter()
            .all(|c| (MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES).contains(&c.len)
                || c == first.last().unwrap()));
        assert_eq!(
            first.iter().map(|c| u64::from(c.len)).sum::<u64>(),
            6 * 1024 * 1024
        );
    }

    #[test]
    fn an_insertion_at_the_start_leaves_later_chunks_alone() {
        let dir = TempDir::new("read-insert");
        let body = pseudo(12 * 1024 * 1024, 2);
        let plain = dir.path().join("plain");
        let shifted = dir.path().join("shifted");
        std::fs::write(&plain, &body).unwrap();
        let mut moved = b"inserted at the start".to_vec();
        moved.extend_from_slice(&body);
        std::fs::write(&shifted, moved).unwrap();
        let a = cut(&plain, 3);
        let b = cut(&shifted, 3);
        let shared = a
            .iter()
            .filter(|chunk| b.iter().any(|other| other.id == chunk.id))
            .count();
        assert!(shared + 3 >= a.len(), "{shared} of {}", a.len());
        assert!(a.len() >= 4);
    }

    #[test]
    fn an_empty_file_has_no_chunks() {
        let dir = TempDir::new("read-empty");
        let file = dir.path().join("e");
        std::fs::write(&file, b"").unwrap();
        assert!(cut(&file, 0).is_empty());
    }

    #[test]
    fn only_a_second_name_for_a_file_its_folder_cannot_read_is_foreign() {
        // (names, owner of the file, mode, owner of the folder, its mode)
        for (names, file, mode, folder, of_folder) in [
            (2, 0, 0o100_600, 1000, 0o40_700),
            (2, 1001, 0o100_640, 1000, 0o40_755),
            // In `/tmp` or a folder of a group, root's as they are, anybody may have made it.
            (2, 0, 0o100_600, 0, 0o41_777),
            (2, 1000, 0o100_600, 0, 0o40_775),
        ] {
            let found = second_name_of_another(names, file, mode, folder, of_folder);
            assert!(found, "{file} in a folder of {folder}, {of_folder:o}");
        }
        for (names, file, mode, folder, of_folder) in [
            (1, 0, 0o100_600, 1000, 0o40_700),
            (2, 1000, 0o100_600, 1000, 0o40_700),
            (2, 0, 0o100_644, 1000, 0o40_700),
            (2, 0, 0o100_644, 0, 0o41_777),
            (2, 1000, 0o100_600, 0, 0o40_755),
        ] {
            let found = second_name_of_another(names, file, mode, folder, of_folder);
            assert!(!found, "{file} in a folder of {folder}, {of_folder:o}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_opened_file_is_what_is_looked_at() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let dir = TempDir::new("read-foreign");
        let file = dir.path().join("secret");
        std::fs::write(&file, "secret").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::hard_link(&file, dir.path().join("second")).unwrap();
        let within = Within::new(dir.path()).ok().unwrap();
        let owner = std::fs::metadata(&file).unwrap().uid();
        let opened = |folder_owner| {
            OwnNames {
                inner: &within,
                folder_owner,
                folder_mode: 0o40_700,
            }
            .open(&dir.path().join("second"))
        };
        assert!(opened(owner).is_ok());
        assert!(matches!(opened(owner + 1), Err(Failure::Foreign)));
    }

    #[test]
    fn a_missing_file_is_gone() {
        let dir = TempDir::new("read-gone");
        let outcome = read_alone(
            &dir.path().join("none"),
            None,
            0,
            &mut |_, _| Ok(()),
            &|_| (),
            &|| false,
        );
        assert!(matches!(outcome, Ok(Outcome::Gone)));
    }

    #[test]
    fn a_file_that_keeps_changing_is_kept_as_last_read() {
        let dir = TempDir::new("read-change");
        let file = dir.path().join("c");
        std::fs::write(&file, pseudo(300_000, 4)).unwrap();
        let mut calls = 0;
        let path = file.clone();
        // Appends while the file is read: the size no longer matches after each attempt.
        let mut emit = |_: ChunkId, _: Vec<u8>| {
            calls += 1;
            let mut handle = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            std::io::Write::write_all(&mut handle, b"more").unwrap();
            Ok(())
        };
        let Ok(Outcome::Read(read)) = read_alone(&file, None, 0, &mut emit, &|_| (), &|| false)
        else {
            panic!("not read");
        };
        assert!(read.changed);
        assert_eq!(calls, ATTEMPTS);
        assert_eq!(
            read.size,
            read.chunks.iter().map(|c| u64::from(c.len)).sum::<u64>()
        );
    }

    #[test]
    fn a_file_that_settles_is_read_again() {
        let dir = TempDir::new("read-settle");
        let file = dir.path().join("s");
        std::fs::write(&file, pseudo(300_000, 5)).unwrap();
        let path = file.clone();
        let mut first = true;
        let mut emit = |_: ChunkId, _: Vec<u8>| {
            if std::mem::take(&mut first) {
                std::fs::write(&path, pseudo(310_000, 6)).unwrap();
            }
            Ok(())
        };
        let Ok(Outcome::Read(read)) = read_alone(&file, None, 0, &mut emit, &|_| (), &|| false)
        else {
            panic!("not read");
        };
        assert!(!read.changed);
        assert_eq!(read.size, 310_000);
    }

    #[test]
    fn stopping_ends_the_read() {
        let dir = TempDir::new("read-stop");
        let file = dir.path().join("a");
        std::fs::write(&file, pseudo(1_000_000, 8)).unwrap();
        assert!(read_alone(&file, None, 0, &mut |_, _| Ok(()), &|_| (), &|| true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_is_a_failure_with_a_reason() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("read-denied");
        let file = dir.path().join("secret");
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&file).is_ok() {
            return; // running as root
        }
        let Ok(Outcome::Failed(message)) =
            read_alone(&file, None, 0, &mut |_, _| Ok(()), &|_| (), &|| false)
        else {
            panic!("expected a failure");
        };
        assert_eq!(message.message, "Cannot be read: access denied.");
    }

    #[test]
    fn cloud_placeholders_are_recognised() {
        assert!(cloud_only(0x40_0000));
        assert!(cloud_only(0x4_0000 | 0x20));
        assert!(cloud_only(0x1000));
        assert!(!cloud_only(0x20 | 0x400));
    }

    #[cfg(unix)]
    fn with_timeout<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(work());
        });
        receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the read hangs")
    }

    #[cfg(unix)]
    fn failed(path: std::path::PathBuf, expected: Option<FileId>) -> String {
        with_timeout(move || {
            match read_alone(&path, expected, 0, &mut |_, _| Ok(()), &|_| (), &|| false) {
                Ok(Outcome::Failed(said)) => said.message,
                Ok(Outcome::Swapped) => Failure::Swapped.said().message,
                _ => "not a failure".to_owned(),
            }
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_in_place_of_a_file_does_not_block() {
        let dir = TempDir::new("read-pipe");
        let fifo = dir.path().join("p");
        if !std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success())
        {
            return;
        }
        assert_eq!(failed(fifo, None), "Is no regular file any more.");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_a_file_is_not_followed() {
        let dir = TempDir::new("read-link");
        let target = dir.path().join("target");
        std::fs::write(&target, b"secret").unwrap();
        let link = dir.path().join("l");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            failed(link, None),
            "Replaced by something else while it was opened."
        );
    }

    #[cfg(unix)]
    #[test]
    fn another_file_at_the_path_is_a_warning() {
        let dir = TempDir::new("read-swap");
        let file = dir.path().join("f");
        std::fs::write(&file, b"one").unwrap();
        let seen = file_id(
            &std::fs::symlink_metadata(&file).unwrap(),
            Numbers::of_path(&file),
        );
        assert!(seen.is_some());
        let other = dir.path().join("g");
        std::fs::write(&other, b"two").unwrap();
        std::fs::rename(&other, &file).unwrap();
        assert_eq!(
            failed(file.clone(), seen),
            "Replaced by something else while it was opened."
        );
        let now = file_id(
            &std::fs::symlink_metadata(&file).unwrap(),
            Numbers::of_path(&file),
        );
        let ok = read_alone(&file, now, 0, &mut |_, _| Ok(()), &|_| (), &|| false);
        assert!(matches!(ok, Ok(Outcome::Read(_))));
    }

    #[cfg(unix)]
    #[test]
    fn without_lasting_numbers_only_the_device_tells_where_a_file_lies() {
        let dir = TempDir::new("read-numbers");
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        std::fs::write(&one, b"1").unwrap();
        std::fs::write(&two, b"2").unwrap();
        let id = |path: &Path, numbers| file_id(&std::fs::symlink_metadata(path).unwrap(), numbers);
        assert_ne!(id(&one, Numbers::Lasting), id(&two, Numbers::Lasting));
        let (first, second) = (id(&one, Numbers::Unreliable), id(&two, Numbers::Unreliable));
        assert_eq!(first, second);
        assert_eq!(first.map(|(_, inode)| inode), Some(0));
        assert_eq!(
            first.map(|(device, _)| device),
            id(&one, Numbers::Lasting).map(|i| i.0)
        );
    }

    #[test]
    fn bytes_are_counted_as_they_are_read() {
        let dir = TempDir::new("read-count");
        let file = dir.path().join("a");
        std::fs::write(&file, pseudo(3_000_000, 9)).unwrap();
        let seen = std::cell::Cell::new(0u64);
        let outcome = read_alone(
            &file,
            None,
            0,
            &mut |_, _| Ok(()),
            &|n| seen.set(seen.get() + n),
            &|| false,
        );
        assert!(matches!(outcome, Ok(Outcome::Read(_))));
        assert_eq!(seen.get(), 3_000_000);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_another_program_holds_back_is_read_when_it_lets_go() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let dir = TempDir::new("read-oplock");
        let path = dir.path().join("held");
        std::fs::write(&path, pseudo(300_000, 3)).unwrap();
        let expected = cut(&path, 1);
        let holder = crate::testutil::oplock::Holder::new(&path);
        let (sender, receiver) = mpsc::channel();
        let reading = path.clone();
        let begun = Instant::now();
        std::thread::spawn(move || {
            let outcome = read_alone(&reading, None, 1, &mut |_, _| Ok(()), &|_| (), &|| false);
            let _ = sender.send(match outcome {
                Ok(Outcome::Read(read)) => Some((read.chunks, begun.elapsed())),
                _ => None,
            });
        });
        assert!(holder.is_asked(10_000), "the open did not touch the oplock");
        // The open waits for the holder and neither fails nor reads what the holder may still change.
        assert!(receiver.recv_timeout(Duration::from_millis(500)).is_err());
        holder.release();
        let (chunks, took) = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("the read hangs")
            .expect("the read failed");
        assert_eq!(chunks, expected);
        assert!(took >= Duration::from_millis(500), "{took:?}");
    }

    /// A program that never answers must not hold up the run: the open is given up after a while, and
    /// the file counts as one that another program holds, which a shadow copy may still read.
    #[cfg(windows)]
    #[test]
    fn an_oplock_nobody_answers_does_not_hold_the_read_up() {
        use std::time::{Duration, Instant};

        let dir = TempDir::new("read-oplock-silent");
        let path = dir.path().join("held");
        std::fs::write(&path, pseudo(300_000, 3)).unwrap();
        let holder = crate::testutil::oplock::Holder::new(&path);
        let within = Within::new(dir.path())
            .ok()
            .unwrap()
            .patience(Duration::from_millis(700), Duration::from_secs(60));
        let begun = Instant::now();
        let outcome = read_file(
            &within,
            &path,
            None,
            1,
            &mut |_, _| Ok(()),
            &|_| (),
            &|| false,
        );
        let took = begun.elapsed();
        assert!(matches!(outcome, Ok(Outcome::Locked { counted: 0 })));
        assert!(holder.is_asked(0));
        assert!(
            took >= Duration::from_millis(600) && took < Duration::from_secs(5),
            "{took:?}"
        );
        // The wait that was cut off leaves nothing behind for the next file.
        let other = dir.path().join("other");
        std::fs::write(&other, b"free").unwrap();
        let outcome = read_file(
            &within,
            &other,
            None,
            1,
            &mut |_, _| Ok(()),
            &|_| (),
            &|| false,
        );
        assert!(matches!(outcome, Ok(Outcome::Read(_))));
        // And the holder lets go at last.
        holder.release();
        let outcome = read_file(
            &within,
            &path,
            None,
            1,
            &mut |_, _| Ok(()),
            &|_| (),
            &|| false,
        );
        assert!(matches!(outcome, Ok(Outcome::Read(_))));
    }

    /// One cut-off wait per file is not enough: with many files that nobody gives up the run would
    /// still take hours. After the budget of the run is used up, such a file is told at once.
    #[cfg(windows)]
    #[test]
    fn many_files_nobody_gives_up_do_not_hold_the_run_up_for_long() {
        use std::time::{Duration, Instant};

        let dir = TempDir::new("read-oplock-many");
        let (patience, budget, files) = (Duration::from_secs(2), Duration::from_secs(2), 12);
        let within = Within::new(dir.path())
            .ok()
            .unwrap()
            .patience(patience, budget);
        let mut holders = Vec::new();
        let mut paths = Vec::new();
        for number in 0..files {
            let path = dir.path().join(format!("held{number}"));
            std::fs::write(&path, b"x").unwrap();
            holders.push(crate::testutil::oplock::Holder::new(&path));
            paths.push(path);
        }
        let begun = Instant::now();
        for path in &paths {
            let outcome = read_file(&within, path, None, 1, &mut |_, _| Ok(()), &|_| (), &|| {
                false
            });
            assert!(matches!(outcome, Ok(Outcome::Locked { counted: 0 })));
        }
        let took = begun.elapsed();
        // Without a budget it would be the patience for each of them, 24 s. The room above the
        // budget is for a machine that is busy.
        assert!(took >= budget && took < Duration::from_secs(12), "{took:?}");
        drop(holders);
        // A file that is free is read at once, also after the budget is used up.
        let free = dir.path().join("free");
        std::fs::write(&free, b"free").unwrap();
        let outcome = read_file(
            &within,
            &free,
            None,
            1,
            &mut |_, _| Ok(()),
            &|_| (),
            &|| false,
        );
        assert!(matches!(outcome, Ok(Outcome::Read(_))));
    }
}
