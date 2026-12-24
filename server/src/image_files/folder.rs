//! The names in a node of a folder's index.

/// Of the 8.3 name beside a long one.
const SHORT: u8 = 2;
const LAST: u16 = 2;
const HAS_NODE: u16 = 1;
const IS_FOLDER: u32 = 0x1000_0000;
/// Of `$FILE_NAME` before the name.
const KEY_HEAD: usize = 66;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub name: String,
    /// The record of the file table, and which use of it is meant.
    pub number: u64,
    pub sequence: u16,
    /// As the folder has it: good for sorting, the record itself decides.
    pub is_folder: bool,
}

/// Adds the names of a node, and the places of the nodes below it. `None` when it is damaged.
pub fn read_node(node: &[u8], names: &mut Vec<Name>, below: &mut Vec<u64>) -> Option<()> {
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
            below.push(long(entry, len.checked_sub(8).filter(|at| *at >= 16)?)?);
        }
        if flags & LAST != 0 {
            return Some(());
        }
        names.extend(name(long(entry, 0)?, entry.get(16..16 + key)?)?);
        at += len;
    }
}

/// `Some(None)` for a name that is not shown.
fn name(file: u64, key: &[u8]) -> Option<Option<Name>> {
    let len = usize::from(*key.get(64)?) * 2;
    let units = key.get(KEY_HEAD..KEY_HEAD + len)?;
    let number = file & 0xFFFF_FFFF_FFFF;
    if key[65] == SHORT || number < super::ntfs::FIRST_FILE {
        return Some(None);
    }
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
    // No system makes such names; whoever did wants to get out of the folder.
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return None;
    }
    Some(Some(Name {
        name,
        number,
        sequence: (file >> 48) as u16,
        is_folder: int(key, 56)? & IS_FOLDER != 0,
    }))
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
