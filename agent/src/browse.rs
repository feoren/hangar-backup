//! Lists one folder for the folder picker of the web interface.

use crate::shared::Said;
use hangar_backup_protocol::reason;
use std::cmp::Ordering;
use std::fs;
use std::path::Path;

use hangar_backup_protocol::agent::{BrowseEntry, CommandResult, MAX_BROWSE_ENTRIES};
use hangar_backup_protocol::validate_path;

use crate::paths::{join, name_text, to_system};
use crate::place::{id_at, own_file, own_folder, Private};

/// What lies directly in `path`, folders first; without a path the places everything begins at.
pub fn list(path: Option<&str>, private: &Private) -> CommandResult {
    let Some(path) = path else {
        return CommandResult::Browsed {
            entries: roots(),
            more: false,
        };
    };
    match validate_path(path).map(|()| children(path, &to_system(path), private)) {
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

fn children(
    path: &str,
    system: &Path,
    private: &Private,
) -> std::io::Result<(Vec<BrowseEntry>, bool)> {
    let mut entries = Vec::new();
    let here = id_at(system);
    // Below one of the agent's own folders there is nothing to choose.
    if private.is_folder_inside(here) {
        return Ok((entries, false));
    }
    let own = private.is_top(here);
    let mut more = false;
    for entry in fs::read_dir(system)? {
        // One that vanished or cannot be looked at is nothing to choose.
        let Ok(entry) = entry else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name();
        let Some(name) = name_text(&name) else {
            continue;
        };
        let agents = match meta.is_dir() {
            true => own_folder(name),
            false => own_file(name),
        };
        if own && agents {
            continue;
        }
        if meta.is_dir() && private.is_folder_inside(id_at(&entry.path())) {
            continue;
        }
        // Cut while it is read: a folder may hold millions of names.
        if entries.len() >= 2 * MAX_BROWSE_ENTRIES {
            more |= keep_first(&mut entries, MAX_BROWSE_ENTRIES);
        }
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
    more |= keep_first(&mut entries, MAX_BROWSE_ENTRIES);
    Ok((entries, more))
}

/// Sorts and keeps the first `most`; whether that left something out.
fn keep_first(entries: &mut Vec<BrowseEntry>, most: usize) -> bool {
    entries.sort_by(order);
    let more = entries.len() > most;
    entries.truncate(most);
    more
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
        let CommandResult::Browsed { entries, more } = list(Some(&path), &Private::default())
        else {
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
    fn only_the_first_of_too_many_stay_folders_before_files() {
        let entry = |name: &str, is_folder| BrowseEntry {
            path: name.into(),
            name: name.into(),
            is_folder,
            size: None,
        };
        let mut entries = vec![entry("c", false), entry("b", false), entry("z", true)];
        assert!(keep_first(&mut entries, 2));
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["z", "b"]);
        assert!(!keep_first(&mut entries, 2));
    }

    #[test]
    fn of_the_agents_own_folder_its_own_files_are_not_listed() {
        let dir = TempDir::new("browse-own");
        let data = dir.path().join("data");
        for folder in ["hooks", "trial", "photos"] {
            fs::create_dir_all(data.join(folder)).unwrap();
        }
        fs::write(data.join("access.json"), "token").unwrap();
        fs::write(data.join("thesis.docx"), "mine").unwrap();
        let private = Private::new(std::slice::from_ref(&data)).unwrap();
        let listed = |folder: &std::path::Path| {
            let path = to_protocol(folder).unwrap();
            let CommandResult::Browsed { entries, .. } = list(Some(&path), &private) else {
                panic!("not listed");
            };
            entries
                .into_iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(&data), ["hooks", "photos", "thesis.docx"]);
        assert!(listed(&data.join("trial")).is_empty());
        assert_eq!(listed(dir.path()), ["data"]);
    }

    #[test]
    fn it_starts_at_the_roots_and_says_what_cannot_be_listed() {
        let CommandResult::Browsed { entries, .. } = list(None, &Private::default()) else {
            panic!("not listed");
        };
        assert!(!entries.is_empty());
        assert!(entries
            .iter()
            .all(|entry| entry.is_folder && validate_path(&entry.path).is_ok()));
        for path in ["relative", "/a/../b", "/not/there/at/all"] {
            assert!(matches!(
                list(Some(path), &Private::default()),
                CommandResult::Failed { .. }
            ));
        }
    }
}
