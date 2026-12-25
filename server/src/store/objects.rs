//! Encrypted objects as files. One [`Objects`] holds the chunks, another the pages of file lists,
//! each with keys of its own.
//!
//! Layout: `<root>/<first two hex digits>/<name>`, both from a keyed hash of the content id. The
//! plain SHA-256 would tell whoever holds the disk which known files are in the backups.
//!
//! File: sealed ([`Seal`]) with the name as its context, so a file renamed to another object's name
//! does not open.

use std::fmt;
use std::fs;
use std::io::{self, Read as _};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use hangar_backup_protocol::ChunkId;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::files;
use super::key::MasterKey;
use super::seal::{is_current, Seal, SealError, OVERHEAD_BYTES};

pub const TEMPORARY: &str = "tmp";

#[derive(Debug, thiserror::Error)]
pub enum ObjectError {
    #[error("{0} is missing")]
    Missing(ObjectName),
    #[error("{0} is damaged")]
    Damaged(ObjectName),
    #[error("the content does not have the id it was sent with")]
    Mismatch,
    #[error("an object of {bytes} bytes is larger than {limit}")]
    TooLarge { bytes: usize, limit: usize },
    #[error("the system has no random numbers")]
    Random,
    #[error("the disk is full: backups leave {0} bytes free")]
    Full(u64),
    /// More than the free space said fit, or a quota.
    #[error("the disk is full")]
    NoSpace,
    #[error("the disk: {0}")]
    Io(#[from] io::Error),
}

impl From<SealError> for ObjectError {
    fn from(error: SealError) -> Self {
        match error {
            SealError::Random => Self::Random,
            SealError::Io(error) => Self::Io(error),
        }
    }
}

/// The two kinds of objects a store holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKind {
    Chunk,
    /// A page of a file list, a page of a block list or a report.
    List,
}

impl ObjectKind {
    pub const ALL: [Self; 2] = [Self::Chunk, Self::List];

    /// As the database spells it.
    pub fn number(self) -> i64 {
        match self {
            Self::Chunk => 0,
            Self::List => 1,
        }
    }

    pub fn from_number(number: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.number() == number)
    }
}

/// What an object is called on the disk.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectName([u8; 32]);

impl ObjectName {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Half of the name, for the set of objects in use. Should two names ever share it, an unused
    /// object stays; none in use is lost.
    pub fn short(&self) -> u128 {
        let mut half = [0; 16];
        half.copy_from_slice(&self.0[..16]);
        u128::from_be_bytes(half)
    }

    pub fn parse(text: &str) -> Option<Self> {
        text.parse::<ChunkId>().ok().map(|id| Self(*id.as_bytes()))
    }
}

impl fmt::Display for ObjectName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl Serialize for ObjectName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ObjectName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?)
            .ok_or_else(|| de::Error::custom("not the name of an object"))
    }
}

impl fmt::Debug for ObjectName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectName({self})")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stored {
    New,
    /// The same content was there already.
    Known,
}

/// Whether whoever sends an object has sent it before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// It may know that the object is there.
    Before,
    /// It must not learn whether the object is there: another device may have sent it.
    First,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Removed {
    pub objects: u64,
    /// Bytes on the disk.
    pub bytes: u64,
}

/// A change in whether objects sealed in an older way can be sealed anew. Only changes are logged:
/// a disk that refuses every write must not flood the log with one line per chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResealChange {
    Failing,
    Recovered,
}

pub struct Objects {
    root: PathBuf,
    seal: Seal,
    name_key: Zeroizing<[u8; 32]>,
    max_bytes: usize,
    /// What the objects are, for the log.
    purpose: String,
    /// Whether the last attempt to seal an object anew failed.
    reseal_failing: AtomicBool,
}

impl Objects {
    /// Creates the folders. `purpose` separates the keys; no object's plain bytes exceed `max_bytes`.
    pub fn open(
        root: PathBuf,
        key: &MasterKey,
        purpose: &str,
        max_bytes: usize,
    ) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        fs::create_dir_all(root.join(TEMPORARY))?;
        for first in 0..=u8::MAX {
            fs::create_dir_all(root.join(format!("{first:02x}")))?;
        }
        files::sync_folder(&root)?;
        if let Some(parent) = root.parent() {
            files::sync_folder(parent)?;
        }
        Ok(Self {
            root,
            seal: Seal::new(key, purpose),
            name_key: key.derive(&format!("{purpose}-name")),
            max_bytes,
            purpose: purpose.to_owned(),
            reseal_failing: AtomicBool::new(false),
        })
    }

    /// Whether there is any object below `root`, without the key.
    pub fn any_in(root: &Path) -> io::Result<bool> {
        Ok(walk(root, &mut |_, _| ControlFlow::Break(()))?.is_break())
    }

    /// Removes what a crash left half written. Works without the key and before the database is
    /// opened, which needs the space on a full disk.
    pub fn remove_half_written(root: &Path) -> io::Result<()> {
        let entries = match fs::read_dir(root.join(TEMPORARY)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let is_ours = entry.file_name().to_str().is_some_and(is_half_written);
            // The type of a link is that of the link.
            if is_ours && entry.file_type()?.is_file() {
                files::remove_if_there(&entry.path())?;
            }
        }
        Ok(())
    }

    pub fn name_of(&self, id: &ChunkId) -> ObjectName {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.name_key.as_ref())
            .expect("HMAC takes a key of any length");
        mac.update(id.as_bytes());
        ObjectName(mac.finalize().into_bytes().into())
    }

    /// Hides a length in the database, and shows it again when applied twice. Each name has one
    /// length only, so one mask per name is enough.
    pub fn mask(&self, name: &ObjectName, len: u32) -> u32 {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.name_key.as_ref())
            .expect("HMAC takes a key of any length");
        mac.update(b"length");
        mac.update(&name.0);
        let digest = mac.finalize().into_bytes();
        len ^ u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]])
    }

    fn path(&self, name: &ObjectName) -> PathBuf {
        let text = name.to_string();
        self.root.join(&text[..2]).join(text)
    }

    /// A file cut to nothing counts as missing. Any other damage only reading finds.
    pub fn contains(&self, name: &ObjectName) -> io::Result<bool> {
        match files::metadata(&self.path(name)) {
            Ok(file) => Ok(file.len() > OVERHEAD_BYTES as u64),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// What an object takes on the disk; nothing when it is not there.
    pub fn stored_len(&self, name: &ObjectName) -> io::Result<u64> {
        match files::metadata(&self.path(name)) {
            Ok(file) => Ok(file.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        }
    }

    /// Stores `plain`, whose id must be `id`. On success it is on the disk for good. An object
    /// that is there but damaged is replaced, and so is every one the sender sends for the
    /// [`Sent::First`] time. Nothing new is stored unless `reserve` bytes stay free, and room for
    /// many more files ([`files::has_room_for_files`]).
    pub fn put(
        &self,
        id: &ChunkId,
        plain: &[u8],
        reserve: u64,
        sent: Sent,
    ) -> Result<(ObjectName, Stored), ObjectError> {
        if plain.len() > self.max_bytes {
            return Err(ObjectError::TooLarge {
                bytes: plain.len(),
                limit: self.max_bytes,
            });
        }
        if ChunkId::of(plain) != *id {
            return Err(ObjectError::Mismatch);
        }
        let name = self.name_of(id);
        if sent == Sent::First {
            // Written whether it is there or not, over the one there in one step: reading it
            // instead would answer sooner, and tell a device that another one has the same file.
            self.write(&name, plain, reserve)?;
            return Ok((name, Stored::New));
        }
        // Missing, damaged or on a bad sector: written anew in any case.
        if self.check(&name, reserve).is_ok() {
            // Whoever wrote it may not have come this far yet.
            if let Some(folder) = self.path(&name).parent() {
                files::sync_folder(folder)?;
            }
            return Ok((name, Stored::Known));
        }
        self.write(&name, plain, reserve)?;
        Ok((name, Stored::New))
    }

    /// Reads an object to find damage, and seals one anew that was sealed in an older way.
    pub fn check(&self, name: &ObjectName, reserve: u64) -> Result<usize, ObjectError> {
        let (sealed, plain) = self.read(name)?;
        if !is_current(&sealed) {
            // Whatever keeps it from being written: it stays readable as it is, and the next full
            // backup tries again. An error here would ask the agent for a chunk that is there.
            let written = self.write(name, &plain, reserve);
            match (self.note_reseal(written.is_ok()), written) {
                (Some(ResealChange::Failing), Err(error)) => eprintln!(
                    "warning: {} objects sealed in an older way cannot be sealed anew: {}; \
                     they stay readable, and later backups try again",
                    self.purpose,
                    cause(&error)
                ),
                (Some(ResealChange::Recovered), _) => eprintln!(
                    "{} objects sealed in an older way are sealed anew again",
                    self.purpose
                ),
                _ => {}
            }
        }
        Ok(plain.len())
    }

    /// Remembers how an attempt to seal an object anew ended; says so when that changes.
    fn note_reseal(&self, written: bool) -> Option<ResealChange> {
        let was_failing = self.reseal_failing.swap(!written, Ordering::Relaxed);
        match (was_failing, written) {
            (false, false) => Some(ResealChange::Failing),
            (true, true) => Some(ResealChange::Recovered),
            _ => None,
        }
    }

    fn write(&self, name: &ObjectName, plain: &[u8], reserve: u64) -> Result<(), ObjectError> {
        self.write_sealed(name, &self.seal.seal(&name.0, plain)?, reserve)
    }

    fn write_sealed(
        &self,
        name: &ObjectName,
        sealed: &[u8],
        reserve: u64,
    ) -> Result<(), ObjectError> {
        if fs4::available_space(&self.root)? < reserve.saturating_add(sealed.len() as u64)
            // Without a reserve it is what must still fit on a full disk.
            || (reserve > 0 && !files::has_room_for_files(&self.root)?)
        {
            return Err(ObjectError::Full(reserve));
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| ObjectError::Random)?;
        let temporary = self
            .root
            .join(TEMPORARY)
            .join(format!("{:032x}", u128::from_be_bytes(random)));
        files::write_durably(&temporary, &self.path(name), sealed).map_err(|error| {
            match files::is_full(&error) {
                true => ObjectError::NoSpace,
                false => ObjectError::Io(error),
            }
        })
    }

    /// The plain bytes, checked: damaged, swapped or foreign files are an error, never content.
    pub fn get(&self, name: &ObjectName) -> Result<Vec<u8>, ObjectError> {
        self.read(name).map(|(_, plain)| plain)
    }

    /// The file as it is, checked, for the second copy.
    pub fn sealed(&self, name: &ObjectName) -> Result<Vec<u8>, ObjectError> {
        self.read(name).map(|(sealed, _)| sealed)
    }

    /// Takes an object back from the second copy, if these bytes are really it.
    pub fn heal(
        &self,
        name: &ObjectName,
        sealed: &[u8],
        reserve: u64,
    ) -> Result<bool, ObjectError> {
        if self.open_sealed(name, sealed).is_none() {
            return Ok(false);
        }
        self.write_sealed(name, sealed, reserve)?;
        Ok(true)
    }

    /// The largest an object may be on the disk.
    pub fn max_sealed_bytes(&self) -> usize {
        OVERHEAD_BYTES + zstd::zstd_safe::compress_bound(self.max_bytes)
    }

    /// The plain bytes, if `sealed` is really this object.
    pub fn open_sealed(&self, name: &ObjectName, sealed: &[u8]) -> Option<Vec<u8>> {
        self.seal
            .open(&name.0, sealed, self.max_bytes)
            .filter(|plain| self.name_of(&ChunkId::of(plain)) == *name)
    }

    /// Whether the folder itself is there. Without it every object looks missing.
    pub fn is_there(&self) -> bool {
        self.root.join(TEMPORARY).is_dir()
    }

    /// The file as it is, and the plain bytes.
    fn read(&self, name: &ObjectName) -> Result<(Vec<u8>, Vec<u8>), ObjectError> {
        let limit = self.max_sealed_bytes();
        let mut sealed = Vec::new();
        match files::open(&self.path(name)) {
            Ok(file) => file.take(limit as u64 + 1).read_to_end(&mut sealed)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ObjectError::Missing(*name))
            }
            Err(error) => return Err(error.into()),
        };
        let plain = self
            .open_sealed(name, &sealed)
            .ok_or(ObjectError::Damaged(*name))?;
        Ok((sealed, plain))
    }

    /// What all objects take on the disk; `None` once `stop` says so.
    pub fn total_bytes(&self, stop: impl Fn() -> bool) -> io::Result<Option<u64>> {
        let mut total = 0;
        let flow = walk(&self.root, &mut |_, entry| {
            if stop() {
                return ControlFlow::Break(());
            }
            // One deleted meanwhile takes nothing any more.
            total += entry.metadata().map_or(0, |meta| meta.len());
            ControlFlow::Continue(())
        })?;
        Ok(flow.is_continue().then_some(total))
    }

    pub fn free_bytes(&self) -> io::Result<u64> {
        fs4::available_space(&self.root)
    }

    pub fn disk_bytes(&self) -> io::Result<u64> {
        fs4::total_space(&self.root)
    }

    /// Deletes every object `may_go` lets go and tells `gone` about it; what that answers lives until
    /// the file is gone. Stops early, with `false`, once `stop` says so.
    pub fn remove_where<G>(
        &self,
        mut may_go: impl FnMut(&ObjectName, &fs::DirEntry) -> Option<G>,
        stop: impl Fn() -> bool,
        mut gone: impl FnMut(&ObjectName),
    ) -> Result<(Removed, bool), ObjectError> {
        let mut removed = Removed::default();
        let mut failed = None;
        let flow = walk(&self.root, &mut |name, entry| {
            if stop() {
                return ControlFlow::Break(());
            }
            let Some(_guard) = may_go(&name, entry) else {
                return ControlFlow::Continue(());
            };
            let delete = || {
                let bytes = entry.metadata()?.len();
                fs::remove_file(entry.path())?;
                Ok(bytes)
            };
            match delete() {
                Ok(bytes) => {
                    gone(&name);
                    removed.objects += 1;
                    removed.bytes += bytes;
                    ControlFlow::Continue(())
                }
                Err(error) => {
                    failed = Some(error);
                    ControlFlow::Break(())
                }
            }
        })?;
        match failed {
            Some(error) => Err(ObjectError::Io(error)),
            None => Ok((removed, flow.is_continue())),
        }
    }
}

/// Why writing failed, without the name of the object or a path.
fn cause(error: &ObjectError) -> String {
    match error {
        ObjectError::Full(_) | ObjectError::NoSpace => "the disk is full".to_owned(),
        ObjectError::Random => "the system has no random numbers".to_owned(),
        ObjectError::Io(error) => format!("the disk: {}", error.kind()),
        ObjectError::Missing(_) => "it is missing".to_owned(),
        ObjectError::Damaged(_) => "it is damaged".to_owned(),
        ObjectError::Mismatch | ObjectError::TooLarge { .. } => "it does not fit".to_owned(),
    }
}

/// Whether a file in [`TEMPORARY`] is called as this server calls them.
pub fn is_half_written(name: &str) -> bool {
    let is_digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    name.len() == 32 && name.bytes().all(is_digit)
}

/// Visits every object file. Files that are none of ours are left alone.
fn walk(
    root: &Path,
    visit: &mut dyn FnMut(ObjectName, &fs::DirEntry) -> ControlFlow<()>,
) -> io::Result<ControlFlow<()>> {
    for first in 0..=u8::MAX {
        let first = format!("{first:02x}");
        let folder = match fs::read_dir(root.join(&first)) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in folder {
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(text) = file_name.to_str().filter(|text| text.starts_with(&first)) else {
                continue;
            };
            if let Some(name) = ObjectName::parse(text) {
                if visit(name, &entry).is_break() {
                    return Ok(ControlFlow::Break(()));
                }
            }
        }
    }
    Ok(ControlFlow::Continue(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 64 * 1024;

    fn open(test: &str) -> Objects {
        let root = crate::place::place("objects").join(test);
        let _ = fs::remove_dir_all(&root);
        open_again(&root, &MasterKey::generate().unwrap())
    }

    fn open_again(root: &Path, key: &MasterKey) -> Objects {
        Objects::open(root.into(), key, "chunk", LIMIT).unwrap()
    }

    fn put(objects: &Objects, plain: &[u8]) -> Result<(ObjectName, Stored), ObjectError> {
        objects.put(&ChunkId::of(plain), plain, 0, Sent::Before)
    }

    /// Bytes that do not compress.
    fn noise(len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        getrandom::fill(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn content_comes_back_at_every_size_up_to_the_limit() {
        let objects = open("sizes");
        for len in [0, 1, 1000, LIMIT] {
            for plain in [vec![7; len], noise(len)] {
                let (name, _) = put(&objects, &plain).unwrap();
                assert_eq!(objects.get(&name).unwrap(), plain, "{len}");
            }
        }
        assert!(matches!(
            put(&objects, &noise(LIMIT + 1)),
            Err(ObjectError::TooLarge { .. })
        ));
        assert!(matches!(
            objects.put(&ChunkId::of(b"one"), b"two", 0, Sent::Before),
            Err(ObjectError::Mismatch)
        ));
    }

    #[test]
    fn equal_content_is_stored_once_and_tells_nothing_on_the_disk() {
        let objects = open("once");
        let plain = b"a secret everybody could guess ".repeat(20);
        let (name, first) = put(&objects, &plain).unwrap();
        assert_eq!(first, Stored::New);
        assert_eq!(put(&objects, &plain).unwrap(), (name, Stored::Known));
        let sealed = fs::read(objects.path(&name)).unwrap();
        assert!(!sealed.windows(8).any(|part| part == &plain[..8]));
        assert_ne!(name.to_string(), ChunkId::of(&plain).to_string());
    }

    /// Every way a file can be wrong: no flipped bit anywhere, no cut, no added byte passes.
    #[test]
    fn damage_is_always_noticed_and_storing_again_repairs_it() {
        let objects = open("damage");
        let plain = b"content".repeat(10);
        let (name, _) = put(&objects, &plain).unwrap();
        let path = objects.path(&name);
        let good = fs::read(&path).unwrap();
        let damaged = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            matches!(objects.get(&name), Err(ObjectError::Damaged(_)))
        };
        for index in 0..good.len() {
            let mut bad = good.clone();
            bad[index] ^= 1;
            assert!(damaged(&bad), "bit in byte {index}");
            assert!(damaged(&good[..index]), "cut to {index}");
        }
        assert!(damaged(&[good.as_slice(), &[0]].concat()));
        fs::write(&path, b"").unwrap();
        assert!(!objects.contains(&name).unwrap(), "an empty file is none");
        assert_eq!(put(&objects, &plain).unwrap(), (name, Stored::New));
        assert_eq!(objects.get(&name).unwrap(), plain);
        fs::remove_file(&path).unwrap();
        assert!(matches!(objects.get(&name), Err(ObjectError::Missing(_))));
    }

    #[test]
    fn swapped_files_and_another_key_do_not_open() {
        let objects = open("swapped");
        let (one, _) = put(&objects, b"one").unwrap();
        let (two, _) = put(&objects, b"two").unwrap();
        fs::copy(objects.path(&one), objects.path(&two)).unwrap();
        assert!(matches!(objects.get(&two), Err(ObjectError::Damaged(_))));
        assert_eq!(objects.get(&one).unwrap(), b"one");
        let foreign = open_again(&objects.root, &MasterKey::generate().unwrap());
        assert!(matches!(foreign.get(&one), Err(ObjectError::Damaged(_))));
    }

    #[test]
    fn nothing_half_written_stays() {
        let objects = open("leftover");
        let temporary = objects.root.join(TEMPORARY);
        let left = || fs::read_dir(&temporary).unwrap().count();
        // A folder with something in it makes the last step fail.
        let id = ChunkId::of(b"x");
        let path = objects.path(&objects.name_of(&id));
        fs::create_dir_all(path.join("in the way")).unwrap();
        assert!(matches!(
            objects.put(&id, b"x", 0, Sent::Before),
            Err(ObjectError::Io(_))
        ));
        assert_eq!(left(), 0, "after a failure");
        fs::write(temporary.join("5".repeat(32)), b"x").unwrap();
        fs::write(temporary.join("master.key"), b"x").unwrap();
        fs::create_dir(temporary.join("6".repeat(32))).unwrap();
        Objects::remove_half_written(&objects.root).unwrap();
        assert_eq!(left(), 2, "after a crash, and nothing else");
    }

    /// A file of version 1 as it was first written. It must open for as long as there are backups.
    #[test]
    fn a_stored_file_stays_readable() {
        let root = crate::place::place("objects-fixed");
        let _ = fs::remove_dir_all(&root);
        let key = MasterKey::from_recovery_key(
            "HBK1-0707-0707-0707-0707-0707-0707-0707-0707\
             -0707-0707-0707-0707-0707-0707-0707-0707-9363-CAE7",
        )
        .unwrap();
        let objects = open_again(&root, &key);
        let plain = b"Hangar Backup, version 1";
        let name = objects.name_of(&ChunkId::of(plain));
        assert_eq!(
            name.to_string(),
            "146e25b02ac0544b1b919056df53f89ef16bd4858a48e74be9e14651891d4b2b"
        );
        let sealed: Vec<u8> = "0114f5e4873f6363300892d9a9986a4a3a652cd2e2dd1b82e64b1100b77b02873f9a57495e8e4c740d54160b76c594107a5a413827c6d94ab34500d99134ff731f345754cc47b013f94c"
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        fs::write(objects.path(&name), &sealed).unwrap();
        assert_eq!(objects.get(&name).unwrap(), plain);
        let failing = || objects.reseal_failing.load(Ordering::Relaxed);
        assert!(!failing());
        // A full backup seals it anew, but not on a full disk.
        assert_eq!(objects.check(&name, u64::MAX).unwrap(), plain.len());
        assert_eq!(fs::read(objects.path(&name)).unwrap(), sealed);
        assert!(failing(), "the failure is noted");
        // Nor where nothing can be written.
        let temporary = objects.root.join(TEMPORARY);
        fs::remove_dir_all(&temporary).unwrap();
        fs::write(&temporary, b"in the way").unwrap();
        assert_eq!(objects.check(&name, 0).unwrap(), plain.len());
        assert_eq!(fs::read(objects.path(&name)).unwrap(), sealed);
        fs::remove_file(&temporary).unwrap();
        fs::create_dir(&temporary).unwrap();
        // Damage is noticed and not sealed anew.
        let mut damaged = sealed.clone();
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(objects.path(&name), &damaged).unwrap();
        assert!(objects.check(&name, 0).is_err());
        assert_eq!(fs::read(objects.path(&name)).unwrap(), damaged);
        fs::write(objects.path(&name), &sealed).unwrap();
        assert!(failing(), "damage says nothing about sealing anew");
        assert_eq!(objects.check(&name, 0).unwrap(), plain.len());
        let renewed = fs::read(objects.path(&name)).unwrap();
        assert!(is_current(&renewed));
        assert!(!failing(), "the recovery is noted");
        assert_eq!(objects.get(&name).unwrap(), plain);
        objects.check(&name, 0).unwrap();
        assert_eq!(fs::read(objects.path(&name)).unwrap(), renewed, "only once");
    }

    /// One line when sealing anew starts to fail and one when it works again, not one per object.
    #[test]
    fn only_changes_in_sealing_anew_are_logged() {
        let objects = open("reseal");
        let outcomes = [true, false, false, false, true, true, false, true];
        let changes: Vec<_> = outcomes
            .iter()
            .map(|&written| objects.note_reseal(written))
            .collect();
        use ResealChange::{Failing, Recovered};
        assert_eq!(
            changes,
            [
                None,
                Some(Failing),
                None,
                None,
                Some(Recovered),
                None,
                Some(Failing),
                Some(Recovered)
            ]
        );
    }

    #[test]
    fn the_cause_names_neither_object_nor_path() {
        let name = ObjectName::from_bytes([0xab; 32]);
        let io = io::Error::new(io::ErrorKind::PermissionDenied, "C:\\secret\\path");
        for error in [
            ObjectError::Missing(name),
            ObjectError::Damaged(name),
            ObjectError::Io(io),
            ObjectError::Full(7),
        ] {
            let text = cause(&error);
            assert!(!text.contains("abab") && !text.contains("secret"), "{text}");
        }
    }

    #[test]
    fn a_full_disk_takes_nothing_new() {
        let objects = open("full");
        let id = ChunkId::of(b"x");
        let refused = objects.put(&id, b"x", u64::MAX, Sent::Before);
        assert!(matches!(refused, Err(ObjectError::Full(_))));
        assert!(!objects.contains(&objects.name_of(&id)).unwrap());
        objects.put(&id, b"x", 0, Sent::Before).unwrap();
        // What is there already needs no space.
        assert!(objects.put(&id, b"x", u64::MAX, Sent::Before).is_ok());
    }

    #[test]
    fn removing_spares_what_is_kept_and_files_of_others() {
        let objects = open("remove");
        let (kept, _) = put(&objects, b"kept").unwrap();
        let (gone, _) = put(&objects, b"gone").unwrap();
        let foreign = objects.root.join("00").join("notes.txt");
        fs::write(&foreign, b"x").unwrap();
        let (removed, complete) = objects
            .remove_where(|name, _| (*name != kept).then_some(()), || true, |_| {})
            .unwrap();
        assert_eq!((removed.objects, complete), (0, false), "stopped at once");
        let (removed, complete) = objects
            .remove_where(|name, _| (*name != kept).then_some(()), || false, |_| {})
            .unwrap();
        assert_eq!((removed.objects, complete), (1, true));
        assert!(removed.bytes > 0);
        assert!(objects.contains(&kept).unwrap() && foreign.exists());
        assert!(!objects.contains(&gone).unwrap());
    }
}
