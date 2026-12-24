//! The names in the index of a folder.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, RandomState};

use hangar_backup_protocol::disk::ImageUnreadable;

use super::ntfs::Fault;

/// Of the 8.3 name beside a long one.
const SHORT: u8 = 2;
const LAST: u16 = 2;
const HAS_NODE: u16 = 1;
const IS_FOLDER: u32 = 0x1000_0000;
/// Of `$FILE_NAME` before the name.
const KEY_HEAD: usize = 66;

/// What an entry of the index counts beside its name: its place in the list, which may be twice as
/// large while it grows, and what the memory for the name takes around it.
const ENTRY_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub name: Box<str>,
    /// The record of the file table, and which use of it is meant.
    pub number: u64,
    pub sequence: u16,
    /// As the folder has it: good for sorting, the record itself decides.
    pub is_folder: bool,
    /// An earlier entry of the folder has the very same name, which no system makes.
    pub is_again: bool,
}

/// A folder.
#[derive(Debug, Default)]
pub struct Names {
    pub names: Vec<Name>,
    /// Entries that are not among them and should not be there: of the file system itself outside of
    /// the root, or with a short name (8.3) and no long one beside it.
    pub hidden: u64,
    /// The memory they take, about.
    pub bytes: usize,
}

/// Collects the names of a folder, node by node.
pub struct Reader {
    folder: Names,
    /// Nodes still to read.
    pub below: Vec<u64>,
    /// The records of short names.
    short: Vec<u64>,
    is_root: bool,
    most: usize,
    is_full: bool,
}

impl Reader {
    /// `most`: of the memory, for the names and all that is read around them.
    pub fn new(is_root: bool, most: usize) -> Self {
        Self {
            folder: Names::default(),
            below: Vec::new(),
            short: Vec::new(),
            is_root,
            most,
            is_full: false,
        }
    }

    /// Adds the names of a node, and the places of the nodes below it.
    pub fn read(&mut self, node: &[u8]) -> Result<(), Fault> {
        match self.node(node) {
            Some(()) => Ok(()),
            None if self.is_full => Err(Fault::Limit),
            None => Err(Fault::Unreadable(ImageUnreadable::Damaged)),
        }
    }

    fn count(&mut self, bytes: usize) -> Option<()> {
        self.folder.bytes += bytes;
        self.is_full |= self.folder.bytes > self.most;
        (!self.is_full).then_some(())
    }

    /// `None` when it is damaged, or there is no more room.
    fn node(&mut self, node: &[u8]) -> Option<()> {
        self.count(ENTRY_BYTES)?;
        let end = int(node, 4)? as usize;
        let mut at = int(node, 0)? as usize;
        let node = node.get(..end)?;
        if at < 16 {
            return None;
        }
        loop {
            let len = usize::from(short(node, at.checked_add(8)?)?);
            if len < 16 {
                return None;
            }
            let entry = node.get(at..at.checked_add(len)?)?;
            let (key, flags) = (usize::from(short(entry, 10)?), short(entry, 12)?);
            if flags & HAS_NODE != 0 {
                self.below
                    .push(long(entry, len.checked_sub(8).filter(|at| *at >= 16)?)?);
            }
            if flags & LAST != 0 {
                return Some(());
            }
            self.entry(long(entry, 0)?, entry.get(16..16 + key)?)?;
            at += len;
        }
    }

    fn entry(&mut self, file: u64, key: &[u8]) -> Option<()> {
        // Also of what is left out, or a folder of nothing else would have no limit.
        self.count(ENTRY_BYTES)?;
        let number = file & 0xFFFF_FFFF_FFFF;
        let name = name(key)?;
        if number < super::ntfs::FIRST_FILE {
            let is_usual = self.is_root && (name == "." || name.starts_with('$'));
            self.folder.hidden += u64::from(!is_usual);
            return Some(());
        }
        if key[65] == SHORT {
            self.short.push(number);
            return Some(());
        }
        // No system makes such names; whoever did wants to get out of the folder.
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
            return None;
        }
        self.count(name.len())?;
        self.folder.names.push(Name {
            name: name.into_boxed_str(),
            number,
            sequence: (file >> 48) as u16,
            is_folder: int(key, 56)? & IS_FOLDER != 0,
            is_again: false,
        });
        Some(())
    }

    pub fn end(mut self) -> Names {
        // Nearly every short name stands beside the long one of the same file.
        self.short.sort_unstable();
        self.short.dedup();
        let mut has_long = vec![false; self.short.len()];
        for name in &self.folder.names {
            if let Ok(at) = self.short.binary_search(&name.number) {
                has_long[at] = true;
            }
        }
        self.folder.hidden += has_long.iter().filter(|has| !**has).count() as u64;
        drop((has_long, self.short, self.below));
        let hasher = RandomState::new();
        let mut seen = HashSet::with_capacity(self.folder.names.len());
        for name in &mut self.folder.names {
            name.is_again = !seen.insert(hasher.hash_one(&name.name));
        }
        self.folder
    }
}

/// `None` when the key ends before its name.
fn name(key: &[u8]) -> Option<String> {
    let len = usize::from(*key.get(64)?) * 2;
    let units = key.get(KEY_HEAD..KEY_HEAD + len)?;
    let units = units
        .chunks(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]));
    let mut name = String::with_capacity(len);
    for letter in char::decode_utf16(units) {
        match letter {
            Ok(letter) => name.push(letter),
            // Half a letter, which Windows allows. Written out, or two names could look the same.
            Err(half) => name.push_str(&format!("\u{FFFD}{:04x}", half.unpaired_surrogate())),
        }
    }
    Some(name)
}

fn short(bytes: &[u8], at: usize) -> Option<u16> {
    let part = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(part.try_into().ok()?))
}

fn int(bytes: &[u8], at: usize) -> Option<u32> {
    let part = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(part.try_into().ok()?))
}

fn long(bytes: &[u8], at: usize) -> Option<u64> {
    let part = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(part.try_into().ok()?))
}
