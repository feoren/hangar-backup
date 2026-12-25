//! A folder of a backup as a ZIP, piece by piece. Nothing is known about a file but its size until it
//! has gone through, so its check value stands behind it.
//!
//! The files are packed as deflate that does not compress: that form says itself where it ends, so
//! programs that read a ZIP from the front get along too, and the server does not compress for
//! somebody who only wants the files. Sizes above 4 GiB and long lists use ZIP64.

use hangar_backup_protocol::{fold_case, is_invisible};
use sha2::{Digest as _, Sha256};

/// A folder to be packed.
#[derive(Clone)]
pub struct Order {
    pub snapshot: i64,
    /// Everything without it.
    pub folder: Option<String>,
    /// Of the reader's clock, for programs that only know local time.
    pub offset_minutes: i32,
    pub told: Told,
}

/// How the text about what is missing names a file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// With its whole path.
    Whole,
    /// From the folder on: whoever unpacks it must not learn where that was.
    FromFolder,
}

impl Order {
    /// What to tell of a path in the folder.
    pub fn told<'a>(&self, path: &'a str) -> &'a str {
        let above = match (self.told, self.folder.as_deref()) {
            (Told::FromFolder, Some(folder)) => folder.rfind('/').map_or(0, |at| at + 1),
            _ => 0,
        };
        path.get(above..).unwrap_or_default()
    }
}

/// Written with more than 32 bits from here on; a little early, because of what the packing adds.
const LARGE: u64 = 0xF000_0000;
const NONE_16: u16 = u16::MAX;
const NONE_32: u32 = u32::MAX;
/// Of one block of deflate.
const BLOCK: usize = 0xFFFF;
const BLOCK_HEAD: u64 = 5;
/// The last block, which is empty.
pub const END_OF_FILE: [u8; 5] = [1, 0, 0, 0xFF, 0xFF];
/// Between 1601 and 1970, in the unit of Windows.
const WINDOWS_EPOCH: i64 = 116_444_736_000_000_000;

/// One file or folder of the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// With `/`, a folder ends in one.
    pub name: String,
    pub size: u64,
    /// With what the packing adds; see [`packed_size`].
    pub packed: u64,
    pub modified_ns: i64,
    pub mode: Option<u32>,
}

impl Item {
    fn is_folder(&self) -> bool {
        self.name.ends_with('/')
    }

    /// Without content there is nothing to pack.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    fn is_large(&self) -> bool {
        self.size.max(self.packed) >= LARGE
    }

    /// Bit 11: the name is UTF-8. Bit 3: check value and sizes follow the content.
    fn flags(&self) -> u16 {
        if self.is_empty() {
            1 << 11
        } else {
            1 << 11 | 1 << 3
        }
    }

    fn method(&self) -> u16 {
        if self.is_empty() {
            0
        } else {
            8
        }
    }

    fn version(&self) -> u16 {
        if self.is_large() {
            45
        } else {
            20
        }
    }
}

/// How long the content of a file is in the archive, made of pieces of these lengths.
pub fn packed_size(pieces: impl Iterator<Item = u64>) -> u64 {
    let blocks = pieces.map(|len| len + len.div_ceil(BLOCK as u64) * BLOCK_HEAD);
    blocks.sum::<u64>() + END_OF_FILE.len() as u64
}

/// Appends a piece of a file.
pub fn pack(out: &mut Vec<u8>, piece: &[u8]) {
    for block in piece.chunks(BLOCK) {
        let len = block.len() as u16;
        out.push(0);
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(block);
    }
}

/// What stands before a file.
pub fn head(item: &Item, offset_minutes: i32) -> Vec<u8> {
    let mut extra = times(item.modified_ns);
    if item.is_large() {
        // Two sizes, which follow the content.
        extra.extend([1, 0, 16, 0]);
        extra.extend([0; 16]);
    }
    let size = if item.is_large() { NONE_32 } else { 0 };
    let mut out = Vec::with_capacity(30 + item.name.len() + extra.len());
    out.extend(0x0403_4b50_u32.to_le_bytes());
    out.extend(item.version().to_le_bytes());
    out.extend(item.flags().to_le_bytes());
    out.extend(item.method().to_le_bytes());
    out.extend(dos_time(item.modified_ns, offset_minutes));
    out.extend(0_u32.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((item.name.len() as u16).to_le_bytes());
    out.extend((extra.len() as u16).to_le_bytes());
    out.extend(item.name.as_bytes());
    out.extend(extra);
    out
}

/// What stands behind the content of a file.
pub fn tail(item: &Item, crc: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    if item.is_empty() {
        return out;
    }
    out.extend(0x0807_4b50_u32.to_le_bytes());
    out.extend(crc.to_le_bytes());
    if item.is_large() {
        out.extend(item.packed.to_le_bytes());
        out.extend(item.size.to_le_bytes());
    } else {
        out.extend((item.packed as u32).to_le_bytes());
        out.extend((item.size as u32).to_le_bytes());
    }
    out
}

/// The line of a file in the list at the end. `offset`: where its head begins.
pub fn listed(item: &Item, crc: u32, offset: u64, offset_minutes: i32) -> Vec<u8> {
    let packed = if item.is_empty() { 0 } else { item.packed };
    let mut large = Vec::new();
    let mut short = |value: u64, is_large: bool| {
        if is_large {
            large.extend(value.to_le_bytes());
            NONE_32
        } else {
            value as u32
        }
    };
    let size = short(item.size, item.is_large());
    let packed = short(packed, item.is_large());
    let begin = short(offset, offset >= LARGE);
    let mut extra = times(item.modified_ns);
    if !large.is_empty() {
        extra.extend(1_u16.to_le_bytes());
        extra.extend((large.len() as u16).to_le_bytes());
        extra.extend(large);
    }
    // The rights are those of the file without special bits, and its owner can always go on with it.
    let (kind, usual, least) = match item.is_folder() {
        true => (0o040_000, 0o755, 0o700),
        false => (0o100_000, 0o644, 0o600),
    };
    let mode: u32 = kind | item.mode.unwrap_or(usual) & 0o777 | least;
    let attributes = mode << 16 | if item.is_folder() { 0x10 } else { 0 };
    let version = if item.is_large() || offset >= LARGE {
        45
    } else {
        item.version()
    };
    let mut out = Vec::with_capacity(46 + item.name.len() + extra.len());
    out.extend(0x0201_4b50_u32.to_le_bytes());
    // Made on Unix, or the rights would mean nothing.
    out.extend((3_u16 << 8 | 45).to_le_bytes());
    out.extend(version.to_le_bytes());
    out.extend(item.flags().to_le_bytes());
    out.extend(item.method().to_le_bytes());
    out.extend(dos_time(item.modified_ns, offset_minutes));
    out.extend(crc.to_le_bytes());
    out.extend(packed.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((item.name.len() as u16).to_le_bytes());
    out.extend((extra.len() as u16).to_le_bytes());
    // No comment, on the first disk, no text.
    out.extend([0; 6]);
    out.extend(attributes.to_le_bytes());
    out.extend(begin.to_le_bytes());
    out.extend(item.name.as_bytes());
    out.extend(extra);
    out
}

/// The end of the archive: how many entries the list at `begin` has, and how long it is.
pub fn end(count: u64, begin: u64, len: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let large = count >= u64::from(NONE_16) || begin >= LARGE || len >= LARGE;
    if large {
        out.extend(0x0606_4b50_u32.to_le_bytes());
        out.extend(44_u64.to_le_bytes());
        out.extend((3_u16 << 8 | 45).to_le_bytes());
        out.extend(45_u16.to_le_bytes());
        out.extend([0; 8]);
        for value in [count, count, len, begin] {
            out.extend(value.to_le_bytes());
        }
        out.extend(0x0706_4b50_u32.to_le_bytes());
        out.extend(0_u32.to_le_bytes());
        out.extend((begin + len).to_le_bytes());
        out.extend(1_u32.to_le_bytes());
    }
    let (count, len, begin) = match large {
        true => (NONE_16, NONE_32, NONE_32),
        false => (count as u16, len as u32, begin as u32),
    };
    out.extend(0x0605_4b50_u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(len.to_le_bytes());
    out.extend(begin.to_le_bytes());
    out.extend([0; 2]);
    out
}

/// The exact time of the file in UTC, for Unix in seconds and for Windows in tenths of a
/// microsecond.
fn times(modified_ns: i64) -> Vec<u8> {
    let mut extra = Vec::new();
    if let Ok(seconds) = i32::try_from(modified_ns.div_euclid(1_000_000_000)) {
        extra.extend(0x5455_u16.to_le_bytes());
        extra.extend(5_u16.to_le_bytes());
        extra.push(1);
        extra.extend(seconds.to_le_bytes());
    }
    let windows = modified_ns.div_euclid(100) + WINDOWS_EPOCH;
    if windows > 0 {
        extra.extend(0x000a_u16.to_le_bytes());
        extra.extend(32_u16.to_le_bytes());
        extra.extend([0; 4]);
        extra.extend(1_u16.to_le_bytes());
        extra.extend(24_u16.to_le_bytes());
        for _ in 0..3 {
            extra.extend(windows.to_le_bytes());
        }
    }
    extra
}

/// Time and date in local time and steps of two seconds, for programs that read nothing better.
fn dos_time(modified_ns: i64, offset_minutes: i32) -> [u8; 4] {
    let local = modified_ns.div_euclid(1_000_000_000) + i64::from(offset_minutes) * 60;
    let day = crate::clock::Civil::of(local.saturating_mul(1000));
    let (hour, minute, second) = day.time();
    let (time, date) = match day.year {
        ..=1979 => (0, 1 << 5 | 1),
        1980..=2107 => (
            hour << 11 | minute << 5 | (second / 2),
            (day.year - 1980) << 9 | day.month << 5 | day.day,
        ),
        _ => (23 << 11 | 59 << 5 | 29, 127 << 9 | 12 << 5 | 31),
    };
    let [a, b] = (time as u16).to_le_bytes();
    let [c, d] = (date as u16).to_le_bytes();
    [a, b, c, d]
}

/// The path of an entry without the names above the chosen folder, in a form no program can take for
/// a place outside of where it unpacks. `None` when nothing is left, or it is too long for a ZIP.
/// The second is whether a name had to change.
pub fn name_of(path: &str, above: usize, is_folder: bool) -> Option<(String, bool)> {
    let mut changed = false;
    let mut names = Vec::new();
    for (index, name) in parts(path).enumerate() {
        // A drive is a folder of that letter, as with a restore into a folder.
        let letter = name.strip_suffix(':').filter(|letter| {
            letter.len() == 1 && letter.starts_with(|letter: char| letter.is_ascii_alphabetic())
        });
        let name = match letter {
            Some(letter) if index == 0 && !path.starts_with('/') => letter,
            _ => name,
        };
        if index < above {
            continue;
        }
        let safe = safe_name(name);
        changed |= safe != name;
        names.push(safe);
    }
    if names.is_empty() {
        return None;
    }
    let mut name = names.join("/");
    if is_folder {
        name.push('/');
    }
    (name.len() < usize::from(NONE_16)).then_some((name, changed))
}

/// How many names lie above a folder.
pub fn names_above(folder: &str) -> usize {
    parts(folder).count().saturating_sub(1)
}

fn parts(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|name| !name.is_empty())
}

/// The file in the archive that names what is not in it as it was.
pub const NOTES: &str = "hangar-backup-notes.txt";

/// Turns a name around, hides a part of it or breaks its line, so that a program looks like a
/// picture. What joins letters or chooses the look of a sign belongs to usual names: Persian ones, and
/// many with an emoji.
pub fn misleads(letter: char) -> bool {
    let is_part_of_a_sign = matches!(
        letter,
        '\u{200C}' | '\u{200D}' | '\u{180B}'..='\u{180F}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{E0020}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}'
    );
    is_invisible(letter) && !is_part_of_a_sign
}

/// A name Windows also takes as a plain one. A changed one gets a piece of the hash of the old one, so
/// that no two of them meet.
fn safe_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|letter| match letter {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            letter if misleads(letter) => '_',
            letter => letter,
        })
        .collect();
    if safe.ends_with(['.', ' ']) {
        safe.pop();
        safe.push('_');
    }
    if is_device(&safe) || fold_case(&safe) == fold_case(NOTES) {
        safe.insert(0, '_');
    }
    if safe == name {
        return safe;
    }
    let hash = Sha256::digest(name.as_bytes());
    let mark = format!(
        "~{:02x}{:02x}{:02x}{:02x}",
        hash[0], hash[1], hash[2], hash[3]
    );
    match safe.rfind('.').filter(|dot| *dot > 0) {
        Some(dot) => safe.insert_str(dot, &mark),
        None => safe.push_str(&mark),
    }
    safe
}

/// Names that mean a device in every folder of Windows, also with an ending.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end().to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    number.is_some_and(|rest| {
        let mut letters = rest.chars();
        let digit = letters.next();
        letters.next().is_none()
            && digit.is_some_and(|digit| digit.is_ascii_digit() || "¹²³".contains(digit))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(path: &str, above: usize) -> String {
        name_of(path, above, false).unwrap().0
    }

    #[test]
    fn a_name_begins_with_the_chosen_folder() {
        assert_eq!(names_above("/home/me/docs"), 2);
        assert_eq!(name("/home/me/docs/a.txt", 2), "docs/a.txt");
        assert_eq!(name("C:/Users/a", 0), "C/Users/a");
        assert_eq!(name("//nas/share/a", 0), "nas/share/a");
        assert_eq!(names_above("C:"), 0);
        assert_eq!(name_of("/", 0, true), None);
        assert_eq!(name_of("C:", 0, true), Some(("C/".into(), false)));
        assert_eq!(name_of(&format!("/{}", "x".repeat(70_000)), 0, false), None);
    }

    #[test]
    fn no_name_leaves_the_folder_or_means_something_else() {
        for wrong in [
            "..",
            ".",
            r"..\..\evil",
            "C:",
            "a:b.txt",
            "NUL",
            "nul.txt",
            "com1",
            "LPT9.log",
            "COM¹",
            "aux .txt",
            "end.",
            "end ",
            "a\u{7}b",
            "a\nb",
            "CONIN$",
            "?",
            NOTES,
            "Hangar-Backup-Notes.TXT",
            "photo\u{202E}gpj.exe",
            "a\u{2066}b",
            "a\u{200B}.txt",
        ] {
            let (told, changed) = name_of(&format!("/top/{wrong}"), 1, false).unwrap();
            assert!(changed, "{wrong}");
            assert!(
                !told.contains(['\\', ':', '?', '/', '\n', '\u{7}']),
                "{told}"
            );
            assert!(!is_device(&told) && !told.ends_with(['.', ' ']), "{told}");
            assert!(!told.eq_ignore_ascii_case(NOTES) && !told.contains(misleads));
        }
        for fine in [
            "a.txt",
            "Ä ö.txt",
            "console",
            "COM10",
            ".profile",
            "a~1",
            "日本",
            "❤\u{FE0F}.txt",
            "👨\u{200D}👩\u{200D}👧.jpg",
            "می\u{200C}خواهم.txt",
        ] {
            assert_eq!(name(&format!("/{fine}"), 0), fine);
        }
    }

    #[test]
    fn only_a_letter_with_a_colon_is_a_drive() {
        for short in ["é", "ab", "1:", "::", ":"] {
            let (told, _) = name_of(short, 0, false).unwrap();
            assert_eq!(told, name(&format!("/{short}"), 0), "{short}");
        }
        assert_eq!(name("é/ü", 0), "é/ü");
        assert_eq!(name("d:/a", 0), "d/a");
    }

    #[test]
    fn names_that_change_stay_apart() {
        assert_ne!(name("/a:b.txt", 0), name("/a?b.txt", 0));
        assert!(name("/a:b.txt", 0).ends_with(".txt"));
    }

    #[test]
    fn what_is_packed_is_as_long_as_told() {
        for pieces in [
            vec![1],
            vec![65_535],
            vec![65_536, 3],
            vec![200_000, 70_000],
        ] {
            let mut out = Vec::new();
            for len in &pieces {
                pack(&mut out, &vec![7; *len]);
            }
            out.extend(END_OF_FILE);
            let told = packed_size(pieces.iter().map(|len| *len as u64));
            assert_eq!(out.len() as u64, told);
        }
    }

    #[test]
    fn times_before_1980_and_far_ahead_do_no_harm() {
        assert_eq!(dos_time(0, 0), [0, 0, 0x21, 0]);
        assert_eq!(dos_time(i64::MIN, -14 * 60), [0, 0, 0x21, 0]);
        dos_time(i64::MAX, 14 * 60);
        times(i64::MIN);
        times(i64::MAX);
    }
}
