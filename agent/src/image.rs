//! The image of a source: a file or a block device read as one run of bytes, cut into blocks of 1 MiB
//! and sent through the queue of a run (ADR 0005, slice 1).
//!
//! Every run reads the whole source again and sends only the blocks the server does not know. A
//! block of zeros is kept as such and has no chunk. A source that cannot be read to its end ends the
//! run as failed: an image with a hole in it would restore into something nobody can tell apart from
//! the disk.

use std::collections::HashSet;
use std::fs::{File, Metadata};
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::image::{
    total_blocks, Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES, MAX_IMAGE_PAGE_BLOCKS,
};

use crate::paths;
use crate::place::{self, Dir, PlaceError};
use crate::shared::Shared;
use crate::upload::ChannelSink;
use crate::walk::{Sink, Stopped};

#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("the source cannot be opened: {0}")]
    Open(io::Error),
    #[error("the folder of the source cannot be used: {0}")]
    Place(PlaceError),
    #[error("the source belongs to the Hangar Backup agent")]
    Own,
    #[error("the source is neither a file nor a block device")]
    Kind,
    #[error("the size of the source cannot be told: {0}")]
    Size(io::Error),
    #[error("the source is empty")]
    Empty,
    #[error("the source is larger than an image may be")]
    TooLarge,
    #[error("the source cannot be read at byte {at}: {error}")]
    Read { at: u64, error: io::Error },
    #[error("the source ended at byte {at}, before the size it had when the run began")]
    Short { at: u64 },
}

/// Why the reading of a source ends.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Source(#[from] SourceError),
    /// The run is over, or the receiving end is gone.
    #[error("stopped")]
    Stopped,
}

impl From<Stopped> for ReadError {
    fn from(_: Stopped) -> Self {
        Self::Stopped
    }
}

/// A source opened for reading, with its size.
pub struct Source {
    file: File,
    len: u64,
}

fn file_identity(file: &File) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        file.metadata().ok().map(|meta| (meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        place::id_of(file)
    }
}

/// Where the bytes of an image come from: a size, the bytes at a place, and optionally a way to
/// know that a range holds nothing that is in use, so that it need not be read (ADR 0005).
pub trait Blocks {
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `len` bytes at `at`, all of them or an error.
    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError>;

    /// Whether the range is only free clusters of a volume: it is stored as zeros and not read.
    fn is_free(&mut self, _at: u64, _len: u32) -> bool {
        false
    }

    /// The logical sector size, when the source is a whole disk. It is stored with the image: the
    /// partition table counts in sectors, and a disk with others cannot take it.
    fn sector(&self) -> Option<u32> {
        None
    }
}

impl Blocks for Source {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        Source::read_at(self, at, len)
    }
}

impl Source {
    /// A regular file or a block device. Never a folder, a pipe or a device that has no end, which
    /// would be read for ever.
    pub fn open(path: &str) -> Result<Self, SourceError> {
        let file = if is_device_path(path) {
            open_device(path)?
        } else {
            // Links in front of the name are followed only where nobody else could have put them,
            // and the name itself never: what a link names is not what the admin named.
            let budget = place::Budget::default();
            let (folder, name) = locate(path, &budget).map_err(SourceError::Place)?;
            folder.open_file(&name).map_err(SourceError::Open)?
        };
        let meta = file.metadata().map_err(SourceError::Open)?;
        let len = size_of_block_source(path, &file, &meta)?;
        Ok(Self { file, len })
    }

    /// As [`Source::open`], but never one of the agent's own files, under whatever name.
    pub fn open_keeping_out(path: &str, private: &place::Private) -> Result<Self, SourceError> {
        let source = Self::open(path)?;
        match private.is_file(file_identity(&source.file)) {
            true => Err(SourceError::Own),
            false => Ok(source),
        }
    }

    /// The `len` bytes at `at`, all of them or an error.
    pub fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
        self.file
            .seek(SeekFrom::Start(at))
            .map_err(|error| SourceError::Read { at, error })?;
        let mut bytes = vec![0; len as usize];
        let mut done = 0;
        while done < bytes.len() {
            match self.file.read(&mut bytes[done..]) {
                Ok(0) => {
                    return Err(SourceError::Short {
                        at: at + done as u64,
                    })
                }
                Ok(read) => done += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    return Err(SourceError::Read {
                        at: at + done as u64,
                        error,
                    })
                }
            }
        }
        Ok(bytes)
    }
}

#[cfg(unix)]
fn size_of_block_source(_: &str, file: &File, meta: &Metadata) -> Result<u64, SourceError> {
    use std::os::unix::fs::FileTypeExt as _;
    let kind = meta.file_type();
    if kind.is_file() {
        Ok(meta.len())
    } else if kind.is_block_device() {
        let mut file = file;
        file.seek(SeekFrom::End(0)).map_err(SourceError::Size)
    } else {
        Err(SourceError::Kind)
    }
}

#[cfg(windows)]
fn size_of_block_source(path: &str, file: &File, meta: &Metadata) -> Result<u64, SourceError> {
    // `\\.\PhysicalDrive1`, `\\.\C:` and the like: the only place a device has a name on Windows.
    if is_device_path(path) && !meta.is_dir() {
        device_len(file).map_err(SourceError::Size)
    } else if meta.is_file() {
        Ok(meta.len())
    } else {
        Err(SourceError::Kind)
    }
}

#[cfg(windows)]
fn device_len(file: &File) -> io::Result<u64> {
    use std::os::windows::io::AsRawHandle as _;
    use std::ptr;
    use windows_sys::Win32::System::Ioctl::{GET_LENGTH_INFORMATION, IOCTL_DISK_GET_LENGTH_INFO};
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let mut info = GET_LENGTH_INFORMATION { Length: 0 };
    let mut returned = 0;
    // SAFETY: the handle is open for as long as `file` lives, and the call writes at most the size
    // of `info` into it.
    let done = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            IOCTL_DISK_GET_LENGTH_INFO,
            ptr::null(),
            0,
            (&raw mut info).cast(),
            size_of::<GET_LENGTH_INFORMATION>() as u32,
            &raw mut returned,
            ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    u64::try_from(info.Length).map_err(|_| io::ErrorKind::InvalidData.into())
}

/// A device by its name, which may be a link. Under `/dev/` only a block device counts: other
/// things there are files anybody may write to (`/dev/shm`), pipes, or terminals.
fn open_device(path: &str) -> Result<File, SourceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt as _, OpenOptionsExt as _};
        // Looked at before it is opened: opening some devices has an effect (`/dev/watchdog`
        // arms a timer that restarts the computer when it is not fed).
        let meta = std::fs::metadata(path).map_err(SourceError::Open)?;
        if !meta.file_type().is_block_device() {
            return Err(SourceError::Kind);
        }
        // Not blocking and without a terminal: a pipe must not hold the agent up before it is seen.
        let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits().cast_signed())
            .open(path)
            .map_err(SourceError::Open)?;
        // Once more on what was opened: the name may have led elsewhere by now.
        let meta = file.metadata().map_err(SourceError::Open)?;
        match meta.file_type().is_block_device() {
            true => Ok(file),
            false => Err(SourceError::Kind),
        }
    }
    #[cfg(not(unix))]
    {
        File::open(path).map_err(SourceError::Open)
    }
}

/// Whether a path names a device, which has its own name and may be a link (`/dev/disk/by-id/...`):
/// `\\.\PhysicalDrive1`, `//./C:`, `\\?\C:`, `\\?\Volume{...}` (but not `\\?\C:\file` or `\\?\UNC\...`, which
/// are only longer ways to write a path) and everything below `/dev/`.
pub fn is_device_path(path: &str) -> bool {
    let slashes = path.replace('\\', "/");
    if slashes.starts_with("//./") {
        return true;
    }
    if let Some(rest) = slashes.strip_prefix("//?/") {
        let bytes = rest.as_bytes();
        // `\\?\C:\file` is a path; `\\?\C:` alone is the volume itself.
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/';
        let share = rest
            .get(..4)
            .is_some_and(|start| start.eq_ignore_ascii_case("unc/"));
        return !drive && !share;
    }
    // `//dev//sda` and `/dev/./sda` are the same names as `/dev/sda`.
    let mut names = slashes
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".");
    slashes.starts_with('/') && names.next() == Some("dev") && names.next().is_some()
}

/// The folder of a file the admin named, held open, and the name in it: the file itself is then
/// opened by that name alone, so a link put there meanwhile is not followed. Makes no folder.
pub fn locate(path: &str, budget: &place::Budget) -> Result<(Dir, String), PlaceError> {
    let protocol = if cfg!(windows) {
        paths::windows_protocol(path)
    } else {
        path.to_owned()
    };
    let (folder, name) = protocol.rsplit_once('/').ok_or(PlaceError::Name)?;
    if name.is_empty() {
        return Err(PlaceError::Name);
    }
    let folder = if folder.is_empty() { "/" } else { folder };
    // `resolve` makes what is missing, which nothing here may do.
    if !std::fs::metadata(paths::to_system(folder)).is_ok_and(|meta| meta.is_dir()) {
        return Err(PlaceError::NotFolder);
    }
    let resolved = place::resolve(folder, false, budget)?;
    if resolved.made {
        return Err(PlaceError::NotFolder);
    }
    Ok((resolved.dir, name.to_owned()))
}

/// The sources that images are being read from right now, so that nothing writes to one of them.
static ACTIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn active() -> MutexGuard<'static, Vec<PathBuf>> {
    ACTIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a path leads to: the same for two names of one file, and for a link.
pub fn identity(path: &str) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| match cfg!(windows) {
        // A device has no real path to ask for, and Windows does not tell `C:\A` from `c:/a`.
        true => PathBuf::from(path.replace('/', "\\").to_lowercase()),
        false => PathBuf::from(path),
    })
}

/// Notes a source as being read until it is dropped.
pub struct Reading(PathBuf);

impl Reading {
    pub fn begin(path: &str) -> Self {
        let identity = identity(path);
        active().push(identity.clone());
        Self(identity)
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut active = active();
        if let Some(at) = active.iter().position(|path| *path == self.0) {
            active.remove(at);
        }
    }
}

/// Whether an image is being read from what `path` leads to.
pub fn is_being_read(path: &str) -> bool {
    let identity = identity(path);
    active().contains(&identity)
}

/// Blocks handed over lately, so that the same data twice in a row is sent once. Whatever is older
/// the server knows by then, and says so. Bounded: a disk has millions of blocks.
const RECENT_BLOCKS: usize = 64 * 1024;

/// Reads the source block by block into the queue of a run. Returns the number of parts.
pub fn read(
    sink: &mut ChannelSink,
    source: &mut (impl Blocks + ?Sized),
    shared: &Shared,
    halted: &dyn Fn() -> bool,
) -> Result<u64, ReadError> {
    if source.is_empty() {
        return Err(SourceError::Empty.into());
    }
    let parts = vec![ImagePart {
        len: source.len(),
        sector: source.sector(),
    }];
    let blocks = total_blocks(&parts).ok_or(SourceError::TooLarge)?;
    shared.files.store(parts.len() as u64, Relaxed);
    shared.bytes.store(source.len(), Relaxed);
    let mut listed = Vec::with_capacity(MAX_IMAGE_PAGE_BLOCKS);
    let mut recent = HashSet::new();
    let mut first = 0;
    let block_bytes = u64::from(IMAGE_BLOCK_BYTES);
    for index in 0..blocks {
        if halted() {
            return Err(ReadError::Stopped);
        }
        let at = index * block_bytes;
        let len = u32::try_from((source.len() - at).min(block_bytes)).unwrap_or(IMAGE_BLOCK_BYTES);
        // Only free clusters: zeros, and nothing to read.
        let block = if source.is_free(at, len) {
            Block::Zero
        } else {
            let bytes = source.read_at(at, len)?;
            Shared::add(&shared.bytes_read, u64::from(len));
            let block = Block::of(&bytes);
            if let Block::Chunk(id) = block {
                if recent.len() >= RECENT_BLOCKS {
                    recent.clear();
                }
                if recent.insert(id) {
                    sink.chunk(id, bytes)?;
                }
            }
            block
        };
        listed.push(block);
        if listed.len() == MAX_IMAGE_PAGE_BLOCKS || index + 1 == blocks {
            let count = listed.len() as u64;
            let page = ImagePage {
                // The uploader numbers the pages.
                page: 0,
                parts: parts.clone(),
                first,
                blocks: std::mem::replace(&mut listed, Vec::with_capacity(MAX_IMAGE_PAGE_BLOCKS)),
            };
            sink.blocks(page)?;
            first += count;
        }
    }
    shared.files_read.store(parts.len() as u64, Relaxed);
    Ok(parts.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn a_file_is_a_source_and_a_folder_is_not() {
        let dir = TempDir::new("image-source");
        let file = dir.path().join("disk.img");
        std::fs::write(&file, vec![7u8; 3000]).unwrap();
        let mut source = Source::open(file.to_str().unwrap()).unwrap();
        assert_eq!(source.len(), 3000);
        assert_eq!(source.read_at(2990, 10).unwrap(), vec![7; 10]);
        // Past the size it had: not a short block, an error.
        assert!(matches!(
            source.read_at(2990, 20),
            Err(SourceError::Short { at: 3000 })
        ));
        assert!(Source::open(dir.path().to_str().unwrap()).is_err());
        assert!(matches!(
            Source::open(dir.path().join("none").to_str().unwrap()),
            Err(SourceError::Open(_))
        ));
    }

    #[test]
    fn a_source_that_is_read_is_noted_until_it_is_dropped() {
        let dir = TempDir::new("image-active");
        let file = dir.path().join("disk.img");
        std::fs::write(&file, b"x").unwrap();
        let path = file.to_str().unwrap();
        assert!(!is_being_read(path));
        let reading = Reading::begin(path);
        assert!(is_being_read(path));
        // By another name of the same file.
        let other = dir.path().join(".").join("disk.img");
        assert!(is_being_read(other.to_str().unwrap()));
        drop(reading);
        assert!(!is_being_read(path));
    }

    #[test]
    fn a_file_of_the_agent_is_no_source_under_any_name() {
        let dir = TempDir::new("image-source-own");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("access.json"), b"token").unwrap();
        let other = dir.path().join("disk.img");
        std::fs::hard_link(data.join("access.json"), &other).unwrap();
        let private = place::Private::new(std::slice::from_ref(&data)).unwrap();
        for path in [data.join("access.json"), other] {
            let opened = Source::open_keeping_out(path.to_str().unwrap(), &private);
            assert!(matches!(opened, Err(SourceError::Own)));
        }
        let free = dir.path().join("free.img");
        std::fs::write(&free, b"data").unwrap();
        assert!(Source::open_keeping_out(free.to_str().unwrap(), &private).is_ok());
    }

    #[test]
    fn a_link_is_no_source() {
        let dir = TempDir::new("image-source-link");
        let real = dir.path().join("disk.img");
        std::fs::write(&real, vec![1u8; 100]).unwrap();
        let link = dir.path().join("link.img");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&real, &link).is_ok();
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&real, &link).is_ok();
        if made {
            assert!(Source::open(link.to_str().unwrap()).is_err());
        }
        assert!(Source::open(real.to_str().unwrap()).is_ok());
        // Nor is a folder made for it.
        let nowhere = dir.path().join("no").join("disk.img");
        assert!(matches!(
            Source::open(nowhere.to_str().unwrap()),
            Err(SourceError::Place(_))
        ));
        assert!(!dir.path().join("no").exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_does_not_tell_a_source_by_its_case_or_its_slashes() {
        let dir = TempDir::new("image-case");
        let file = dir.path().join("Disk.img");
        let path = file.to_str().unwrap().to_owned();
        let reading = Reading::begin(&path);
        assert!(is_being_read(&path.to_uppercase()));
        assert!(is_being_read(&path.replace('\\', "/")));
        drop(reading);
        // A device has no real path to ask for.
        let device = Reading::begin(r"\\.\PhysicalDrive7");
        assert!(is_being_read(r"\\.\PHYSICALDRIVE7"));
        drop(device);
    }

    /// Under `/dev/` only a block device is a source, not what anybody may write there.
    #[cfg(unix)]
    #[test]
    fn only_a_block_device_is_a_source_under_dev() {
        for path in ["/dev/null", "/dev/zero", "/dev/shm", "/dev/tty"] {
            if std::path::Path::new(path).exists() {
                assert!(
                    matches!(
                        Source::open(path),
                        Err(SourceError::Kind | SourceError::Open(_))
                    ),
                    "{path}"
                );
            }
        }
        assert!(matches!(Source::open("/dev/null"), Err(SourceError::Kind)));
    }

    /// A pipe under the name of a source does not hold the agent up.
    #[cfg(unix)]
    #[test]
    fn a_pipe_is_no_source_and_does_not_block() {
        let dir = TempDir::new("image-fifo");
        let fifo = dir.path().join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|status| status.success()) {
            assert!(Source::open(fifo.to_str().unwrap()).is_err());
        }
    }

    #[test]
    fn the_names_of_a_device_are_known_in_every_spelling() {
        for device in [
            r"\\.\PhysicalDrive0",
            "//./PhysicalDrive0",
            r"\\.\C:",
            r"\\?\PhysicalDrive0",
            r"\\?\C:",
            "//?/c:",
            "//?/Volume{01234567-89ab-cdef-0123-456789abcdef}/",
            r"\\?\GLOBALROOT\Device\Harddisk0\Partition1",
            "/dev/sda",
            "//dev//sda",
            "/dev/./sda",
            "/dev/disk/by-id/x",
        ] {
            assert!(is_device_path(device), "{device}");
        }
        for file in [
            "/home/me/disk.img",
            r"C:\images\disk.img",
            r"\\?\C:\images\disk.img",
            r"\\?\UNC\nas\share\disk.img",
            r"\\nas\share\disk.img",
            "/devices/disk.img",
            "/dev",
        ] {
            assert!(!is_device_path(file), "{file}");
        }
    }
}
