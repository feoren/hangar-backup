//! Lists one folder for the folder picker of the web interface.

use crate::shared::Said;
use hangar_backup_protocol::reason;
use std::cmp::Ordering;
use std::fs;
use std::path::Path;

use hangar_backup_protocol::agent::{BrowseEntry, CommandResult, MAX_BROWSE_ENTRIES};
use hangar_backup_protocol::validate_path;

use crate::paths::{join, name_text, to_system};

/// What lies directly in `path`, folders first; without a path the places everything begins at.
pub fn list(path: Option<&str>) -> CommandResult {
    let Some(path) = path else {
        return CommandResult::Browsed {
            entries: roots(),
            more: false,
        };
    };
    match validate_path(path).map(|()| children(path, &to_system(path))) {
        Ok(Ok((entries, more))) => CommandResult::Browsed { entries, more },
        Ok(Err(error)) => failed(error.to_string()),
        Err(error) => failed(error.to_string()),
    }
}

fn failed(message: String) -> CommandResult {
    Said::about(reason::FILE_UNREADABLE, message.clone(), message).failed()
}

fn folder(path: &str) -> BrowseEntry {
    BrowseEntry {
        path: path.to_owned(),
        name: path.to_owned(),
        is_folder: true,
        size: None,
    }
}

/// The drives with something in them.
#[cfg(windows)]
fn roots() -> Vec<BrowseEntry> {
    (b'A'..=b'Z')
        .map(|letter| format!("{}:", char::from(letter)))
        .filter(|drive| to_system(drive).is_dir())
        .map(|drive| folder(&drive))
        .collect()
}

#[cfg(not(windows))]
fn roots() -> Vec<BrowseEntry> {
    vec![folder("/")]
}

fn children(path: &str, system: &Path) -> std::io::Result<(Vec<BrowseEntry>, bool)> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(system)? {
        // One that vanished or cannot be looked at is nothing to choose.
        let Ok(entry) = entry else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name();
        let Some(name) = name_text(&name) else {
            continue;
        };
        let path = join(path, name);
        if validate_path(&path).is_ok() {
            entries.push(BrowseEntry {
                path,
                name: name.to_owned(),
                is_folder: meta.is_dir(),
                size: meta.is_file().then_some(meta.len()),
            });
        }
    }
    entries.sort_by(order);
    let more = entries.len() > MAX_BROWSE_ENTRIES;
    entries.truncate(MAX_BROWSE_ENTRIES);
    Ok((entries, more))
}

fn order(a: &BrowseEntry, b: &BrowseEntry) -> Ordering {
    let key = |entry: &BrowseEntry| (!entry.is_folder, entry.name.to_lowercase());
    key(a).cmp(&key(b)).then_with(|| a.name.cmp(&b.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::to_protocol;
    use crate::testutil::TempDir;

    #[test]
    fn folders_come_first_and_every_entry_can_be_chosen() {
        let dir = TempDir::new("browse");
        for folder in ["b", "A"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        fs::write(dir.path().join("a.txt"), b"12345").unwrap();
        let path = to_protocol(dir.path()).unwrap();
        let CommandResult::Browsed { entries, more } = list(Some(&path)) else {
            panic!("not listed");
        };
        assert!(!more);
        let seen: Vec<_> = entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.is_folder, entry.size))
            .collect();
        assert_eq!(
            seen,
            [
                ("A", true, None),
                ("b", true, None),
                ("a.txt", false, Some(5))
            ]
        );
        assert_eq!(entries[2].path, format!("{path}/a.txt"));
    }

    #[test]
    fn it_starts_at_the_roots_and_says_what_cannot_be_listed() {
        let CommandResult::Browsed { entries, .. } = list(None) else {
            panic!("not listed");
        };
        assert!(!entries.is_empty());
        assert!(entries
            .iter()
            .all(|entry| entry.is_folder && validate_path(&entry.path).is_ok()));
        for path in ["relative", "/a/../b", "/not/there/at/all"] {
            assert!(matches!(list(Some(path)), CommandResult::Failed { .. }));
        }
    }
}
