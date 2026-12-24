//! The file list of a snapshot. Every snapshot carries its complete list, whatever its kind, so a
//! restore never needs a chain of backups.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::agent::Platform;
use crate::{ChunkRef, MAX_CHUNK_BYTES};

pub const MAX_PATH_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Absolute on the device, with forward slashes and no trailing one: `C:/Users/me/a.txt`,
    /// `//nas/share/a.txt`, `/home/me/a.txt`.
    pub path: String,
    pub kind: EntryKind,
    /// Nanoseconds since 1970 (UTC), may be negative.
    pub modified_ns: i64,
    /// When the system last noted any change to a file, also one that gave it back its old
    /// modification time; where no system says so, the modification time. Absent when a later
    /// change might not show, and for folders and links: the next backup has to read it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_ns: Option<i64>,
    /// Permission bits on Unix, absent on Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
    /// Owner and group on Unix, as numbers: names belong to the device, not to the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gid: Option<u32>,
    /// These three on Windows only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub readonly: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
}

/// Read through [`FlatKind`]: serde would first collect everything below a tag in a form of its
/// own, which takes twenty times the memory of the JSON, before it looks at a single chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", try_from = "FlatKind")]
pub enum EntryKind {
    File {
        size: u64,
        chunks: Vec<ChunkRef>,
    },
    Directory,
    /// Stored as a link, never followed.
    Symlink {
        target: String,
        /// Windows tells links to folders from links to files.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        folder: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlatKind {
    r#type: KindName,
    size: Option<u64>,
    chunks: Option<Vec<ChunkRef>>,
    target: Option<String>,
    folder: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum KindName {
    File,
    Directory,
    Symlink,
}

impl TryFrom<FlatKind> for EntryKind {
    type Error = &'static str;

    fn try_from(flat: FlatKind) -> Result<Self, Self::Error> {
        match (flat.r#type, flat.size, flat.chunks, flat.target) {
            (KindName::File, Some(size), Some(chunks), None) if flat.folder.is_none() => {
                Ok(Self::File { size, chunks })
            }
            (KindName::Directory, None, None, None) if flat.folder.is_none() => Ok(Self::Directory),
            (KindName::Symlink, None, None, Some(target)) => Ok(Self::Symlink {
                target,
                folder: flat.folder.unwrap_or(false),
            }),
            _ => Err("the fields do not fit the type of the entry"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("the path is empty or too long")]
    Length,
    #[error("the path is not absolute")]
    Relative,
    #[error("the path has an empty, `.` or `..` part, a backslash or a control character")]
    Part,
    #[error("the chunks do not add up to the file's size")]
    Size,
}

/// Checks a path as it goes over the wire. A restore joins these parts below a target folder, so
/// nothing that could climb out of it may pass.
pub fn validate_path(path: &str) -> Result<(), PathError> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES {
        return Err(PathError::Length);
    }
    let bytes = path.as_bytes();
    let drive = bytes[0].is_ascii_alphabetic() && bytes.get(1) == Some(&b':');
    let rest = if drive {
        match bytes.get(2) {
            None => return Ok(()),
            Some(b'/') => &path[3..],
            Some(_) => return Err(PathError::Relative),
        }
    } else if let Some(share) = path.strip_prefix("//") {
        share
    } else if let Some(rest) = path.strip_prefix('/') {
        if rest.is_empty() {
            return Ok(());
        }
        rest
    } else {
        return Err(PathError::Relative);
    };
    let bad = |part: &str| {
        part.is_empty()
            || part == "."
            || part == ".."
            // A colon after the drive would name an alternate data stream or another drive.
            || (drive && part.contains(':'))
            || part.chars().any(|c| c == '\\' && drive || c == '\0')
    };
    if rest.split('/').any(bad) {
        return Err(PathError::Part);
    }
    Ok(())
}

/// The order of a file list: by path parts, so a folder comes directly before everything in it.
pub fn compare_paths(a: &str, b: &str) -> Ordering {
    a.split('/').cmp(b.split('/'))
}

/// Whether `path` lies inside `folder` (not the folder itself).
pub fn is_below(path: &str, folder: &str) -> bool {
    let folder = folder.strip_suffix('/').unwrap_or(folder);
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'))
}

/// What of `path` lies below `folder`, when it is that folder (then empty) or lies in it, compared
/// by whole names. Windows does not tell upper and lower case apart there, see [`fold_case`].
pub fn rest_below<'a>(path: &'a str, folder: &str, platform: Platform) -> Option<&'a str> {
    let same = |a: &str, b: &str| {
        a == b
            || platform == Platform::Windows
                && a.chars().map(fold_letter).eq(b.chars().map(fold_letter))
    };
    let mut rest = Some(path);
    for name in folder.trim_end_matches('/').split('/') {
        let left = rest?;
        let (first, after) = match left.split_once('/') {
            Some((first, after)) => (first, Some(after)),
            None => (left, None),
        };
        if !same(first, name) {
            return None;
        }
        rest = after;
    }
    Some(rest.unwrap_or_default())
}

/// `text` with every letter in one case, as Windows compares names: only letters that stand in
/// pairs of one and one. `ß` is not `SS` there, and neither the dotless `ı` nor `İ` is `i`.
pub fn fold_case(text: &str) -> String {
    text.chars().map(fold_letter).collect()
}

/// One letter as [`fold_case`] has it.
pub fn fold_letter(letter: char) -> char {
    // Nearly every letter of a path, and much faster.
    if letter.is_ascii() {
        return letter.to_ascii_uppercase();
    }
    let mut upper = letter.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(upper), None) if upper.to_lowercase().eq([letter]) => upper,
        _ => letter,
    }
}

impl Entry {
    pub fn validate(&self) -> Result<(), PathError> {
        validate_path(&self.path)?;
        if let EntryKind::File { size, chunks } = &self.kind {
            let fits = chunks
                .iter()
                .all(|chunk| (1..=MAX_CHUNK_BYTES).contains(&chunk.len));
            if !fits || chunks.iter().map(|chunk| u64::from(chunk.len)).sum::<u64>() != *size {
                return Err(PathError::Size);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChunkId;

    #[test]
    fn a_path_lies_below_a_folder_by_whole_names() {
        use Platform::{Linux, Windows};
        for (path, folder, platform, rest) in [
            ("C:/Users/anna", "C:/Users/anna", Windows, Some("")),
            ("C:/Users/anna/a/b", "C:/Users/anna", Windows, Some("a/b")),
            ("C:/Users/annabell", "C:/Users/anna", Windows, None),
            ("C:/Users", "C:/Users/anna", Windows, None),
            ("c:/users/ANNA/a", "C:/Users/Anna", Windows, Some("a")),
            ("C:/J\u{dc}RGEN", "C:/j\u{fc}rgen", Windows, Some("")),
            ("C:/Strau\u{df}/a", "C:/Strauss", Windows, None),
            ("C:/Strauss/a", "C:/Strau\u{df}", Windows, None),
            ("C:/STRAU\u{df}/a", "C:/strau\u{df}", Windows, Some("a")),
            ("C:/\u{130}l/a", "C:/il", Windows, None),
            ("C:/\u{131}l/a", "C:/il", Windows, None),
            ("/home/Anna/a", "/home/anna", Linux, None),
            ("C:/a", "C:", Windows, Some("a")),
            ("C:", "C:", Windows, Some("")),
            ("D:/a", "C:", Windows, None),
            ("/a/b", "/", Linux, Some("a/b")),
            ("/", "/", Linux, Some("")),
            ("//nas/share/a", "//nas/share", Windows, Some("a")),
            ("//nas/shared/a", "//nas/share", Windows, None),
            ("C:", "/", Linux, None),
        ] {
            assert_eq!(
                rest_below(path, folder, platform),
                rest,
                "{path} below {folder}"
            );
        }
    }

    #[test]
    fn absolute_paths_of_every_platform_pass() {
        for path in [
            "/",
            "/home/me/a b.txt",
            "C:",
            "C:/Users/me/Ä.txt",
            "//nas/share/x",
            "/a:b",
            "/a\\b",
        ] {
            assert_eq!(validate_path(path), Ok(()), "{path}");
        }
    }

    #[test]
    fn paths_that_climb_or_hide_are_refused() {
        for path in [
            "",
            "a/b",
            "C:a",
            "/a/../b",
            "C:/a/./b",
            "/a//b",
            "/a/",
            "C:/a\\b",
            "C:/a.txt:stream",
            "//",
            "/a\0b",
        ] {
            assert!(validate_path(path).is_err(), "{path}");
        }
    }

    #[test]
    fn a_folder_sorts_directly_before_its_content() {
        let mut paths = ["/a b", "/a/c", "/a", "/a/b/x", "/a/b", "/a.txt"];
        paths.sort_by(|a, b| compare_paths(a, b));
        assert_eq!(paths, ["/a", "/a/b", "/a/b/x", "/a/c", "/a b", "/a.txt"]);
    }

    #[test]
    fn below_means_inside_the_folder() {
        assert!(is_below("/a/b", "/a"));
        assert!(is_below("/a", "/"));
        assert!(is_below("C:/x", "C:"));
        assert!(!is_below("/ab", "/a"));
        assert!(!is_below("/a", "/a"));
    }

    #[test]
    fn chunks_must_add_up() {
        let chunk = ChunkRef {
            id: ChunkId::of(b"abc"),
            len: 3,
        };
        let entry = |size, chunks| Entry {
            path: "/a".into(),
            kind: EntryKind::File { size, chunks },
            modified_ns: 0,
            changed_ns: None,
            mode: None,
            uid: None,
            gid: None,
            readonly: false,
            hidden: false,
            system: false,
        };
        assert_eq!(entry(6, vec![chunk, chunk]).validate(), Ok(()));
        assert_eq!(entry(0, vec![]).validate(), Ok(()));
        assert_eq!(entry(5, vec![chunk]).validate(), Err(PathError::Size));
    }

    #[test]
    fn the_kind_is_flat_json_and_takes_only_its_own_fields() {
        let id = ChunkId::of(b"abc");
        for (kind, json) in [
            (
                EntryKind::File {
                    size: 3,
                    chunks: vec![ChunkRef { id, len: 3 }],
                },
                serde_json::json!({ "type": "file", "size": 3, "chunks": [{ "id": id, "len": 3 }] }),
            ),
            (
                EntryKind::Directory,
                serde_json::json!({ "type": "directory" }),
            ),
            (
                EntryKind::Symlink {
                    target: "a".into(),
                    folder: false,
                },
                serde_json::json!({ "type": "symlink", "target": "a" }),
            ),
            (
                EntryKind::Symlink {
                    target: "a".into(),
                    folder: true,
                },
                serde_json::json!({ "type": "symlink", "target": "a", "folder": true }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&kind).unwrap(), json);
            assert_eq!(serde_json::from_value::<EntryKind>(json).unwrap(), kind);
        }
        for broken in [
            r#"{"type":"directory","size":1}"#,
            r#"{"type":"file","size":1}"#,
            r#"{"type":"file","size":1,"chunks":[0]}"#,
            r#"{"type":"symlink"}"#,
            r#"{"type":"other"}"#,
            r#"{"type":"directory","more":1}"#,
        ] {
            assert!(
                serde_json::from_str::<EntryKind>(broken).is_err(),
                "{broken}"
            );
        }
    }
}
