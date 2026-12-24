//! What a device says is worth a backup: the usual folders of everybody with a home at it, and its
//! drives (ADR 0007). The lists name users and folders, so they are encrypted and never logged.

use std::collections::HashSet;

use hangar_backup_protocol::agent::{
    CommandResult, Platform, FEATURE_FOLDERS, MAX_DRIVES, MAX_KNOWN_FOLDERS,
};
use hangar_backup_protocol::ease::{
    Drive, FolderKind, HiddenSuggestions, KnownFolder, SuggestedDrive, SuggestedFolder,
    Suggestions, BROWSER_CACHES,
};
use hangar_backup_protocol::{fold_case, validate_path, JobSettings};
use serde::{Deserialize, Serialize};

use super::{is_path_of, Browsing, Commands, Part, Question};
use crate::devices::{has_feature, ONLINE_MS};
use crate::jobs::JobsError;
use crate::names::{from_json, parse};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// How old an answer may get before the server asks by itself.
const FRESH_MS: i64 = 7 * DAY_MS;
/// Paths nobody wants to hear of.
const MAX_HIDDEN: usize = 1000;
/// Of the name of a user, of a drive and of its volume.
const MAX_NAME_CHARS: usize = 200;
/// The length of a pattern a job takes.
const MAX_PATTERN_CHARS: usize = 1000;
/// Of the path of a folder or drive worth a backup: far less than a path can have, as every one is
/// compared with every pattern of every job.
const MAX_PLACE_BYTES: usize = 4096;
const MAX_PLACE_NAMES: usize = 64;
/// No system has longer names.
const MAX_FILE_NAME_CHARS: usize = 255;
/// No name anybody gives a file. A pattern that takes it takes everything in the folder.
const ANY_NAME: &[char] = &['\u{1}'; 40];

#[derive(Serialize, Deserialize)]
struct Said {
    folders: Vec<KnownFolder>,
    drives: Vec<Drive>,
}

#[derive(sqlx::FromRow)]
struct Row {
    platform: String,
    seen_ms: Option<i64>,
    sealed: Option<Vec<u8>>,
    hidden: Option<Vec<u8>>,
}

impl Commands {
    /// Asks a device for its folders and drives, as [`Commands::order_browse`].
    pub async fn order_folders(&self, device: i64, now_ms: i64) -> Result<Browsing<'_>, JobsError> {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT platform, features FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&self.pool)
                .await?;
        let (platform, features) = row.ok_or(JobsError::Unknown)?;
        if !has_feature(&features, FEATURE_FOLDERS) {
            return Err(JobsError::Unsupported);
        }
        Ok(self.ask(device, Question::Folders(parse(&platform)?), now_ms))
    }

    /// The device the server asks by itself, as it has not said anything for a week. Noted at once, so
    /// one that does not answer is asked again tomorrow and holds up no other.
    pub async fn next_to_ask(&self, now_ms: i64) -> Result<Option<i64>, JobsError> {
        // Times from the future are those of a wrong clock.
        let due: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, features FROM devices LEFT JOIN suggestions ON device_id = id
             WHERE last_seen_ms > ?1
               AND (seen_ms IS NULL OR seen_ms <= ?2 OR seen_ms > ?4)
               AND (asked_ms IS NULL OR asked_ms <= ?3 OR asked_ms > ?4)
             ORDER BY COALESCE(asked_ms, 0), id",
        )
        .bind(now_ms - ONLINE_MS)
        .bind(now_ms - FRESH_MS)
        .bind(now_ms - DAY_MS)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await?;
        let next = due
            .into_iter()
            .find(|(_, features)| has_feature(features, FEATURE_FOLDERS));
        let Some((device, _)) = next else {
            return Ok(None);
        };
        sqlx::query(
            "INSERT INTO suggestions (device_id, asked_ms) SELECT id, ?2 FROM devices WHERE id = ?1
             ON CONFLICT (device_id) DO UPDATE SET asked_ms = excluded.asked_ms",
        )
        .bind(device)
        .bind(now_ms)
        .execute(&self.pool)
        .await?;
        Ok(Some(device))
    }

    /// Keeps what a device said.
    pub async fn keep_folders(
        &self,
        device: i64,
        folders: Vec<KnownFolder>,
        drives: Vec<Drive>,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let sealed = self.lock(Part::Folders, device, &Said { folders, drives })?;
        // The device may be gone by now.
        sqlx::query(
            "INSERT INTO suggestions (device_id, seen_ms, sealed)
             SELECT id, ?2, ?3 FROM devices WHERE id = ?1
             ON CONFLICT (device_id) DO UPDATE SET seen_ms = excluded.seen_ms,
               sealed = excluded.sealed",
        )
        .bind(device)
        .bind(now_ms)
        .bind(sealed)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// What the device said last, compared with its jobs as they are now.
    pub async fn suggestions(&self, device: i64) -> Result<Suggestions, JobsError> {
        let mut tx = self.pool.begin().await?;
        let row: Option<Row> = sqlx::query_as(
            "SELECT platform, seen_ms, sealed, hidden
             FROM devices LEFT JOIN suggestions ON device_id = id WHERE id = ?",
        )
        .bind(device)
        .fetch_optional(&mut *tx)
        .await?;
        let row = row.ok_or(JobsError::Unknown)?;
        let jobs: Vec<String> = sqlx::query_scalar("SELECT settings FROM jobs WHERE device_id = ?")
            .bind(device)
            .fetch_all(&mut *tx)
            .await?;
        drop(tx);
        let (Some(seen_ms), Some(sealed)) = (row.seen_ms, row.sealed) else {
            return Err(JobsError::Never);
        };
        let platform: Platform = parse(&row.platform)?;
        let said: Said = self.unlock(Part::Folders, device, &sealed)?;
        let hidden: Vec<String> = match row.hidden {
            Some(sealed) => self.unlock(Part::Hidden, device, &sealed)?,
            None => Vec::new(),
        };
        let hidden: HashSet<String> = hidden.iter().map(|path| same(path, platform)).collect();
        let jobs = jobs
            .iter()
            .map(|settings| from_json(settings))
            .collect::<Result<Vec<JobSettings>, _>>()?;
        // How long it takes is in the hands of the device and of whoever wrote the patterns.
        let work = move || compared(said, seen_ms, &hidden, &jobs, platform);
        match tokio::task::spawn_blocking(work).await {
            Ok(suggestions) => Ok(suggestions),
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => Err(JobsError::Stopping),
        }
    }

    /// Changes which paths of a device nobody wants to hear of. The others stay, also those the
    /// device does not name just now.
    pub async fn hide(&self, device: i64, change: &HiddenSuggestions) -> Result<(), JobsError> {
        // Two changes at once must both count.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row: Option<(String, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT platform, hidden FROM devices LEFT JOIN suggestions ON device_id = id
             WHERE id = ?",
        )
        .bind(device)
        .fetch_optional(&mut *tx)
        .await?;
        let (platform, sealed) = row.ok_or(JobsError::Unknown)?;
        let platform = parse(&platform)?;
        let fits = |path: &String| validate_path(path).is_ok() && is_path_of(platform, path);
        if !change.hide.iter().chain(&change.show).all(fits) {
            return Err(JobsError::Hidden);
        }
        let mut paths: Vec<String> = match sealed {
            Some(sealed) => self.unlock(Part::Hidden, device, &sealed)?,
            None => Vec::new(),
        };
        paths.extend(change.hide.iter().cloned());
        // Whoever is not sure gets to see it.
        let mut gone: HashSet<_> = change
            .show
            .iter()
            .map(|path| same(path, platform))
            .collect();
        paths.retain(|path| gone.insert(same(path, platform)));
        if paths.len() > MAX_HIDDEN {
            return Err(JobsError::Hidden);
        }
        sqlx::query(
            "INSERT INTO suggestions (device_id, hidden) SELECT id, ?2 FROM devices WHERE id = ?1
             ON CONFLICT (device_id) DO UPDATE SET hidden = excluded.hidden",
        )
        .bind(device)
        .bind(self.lock(Part::Hidden, device, &paths)?)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

fn compared(
    said: Said,
    seen_ms: i64,
    hidden: &HashSet<String>,
    jobs: &[JobSettings],
    platform: Platform,
) -> Suggestions {
    let jobs: Vec<Covering> = jobs
        .iter()
        .filter_map(|job| Covering::of(job, platform))
        .collect();
    let is_covered = |path: &str| jobs.iter().any(|job| job.covers(path));
    let is_hidden = |path: &str| hidden.contains(&same(path, platform));
    Suggestions {
        seen_ms,
        folders: said
            .folders
            .into_iter()
            .map(|folder| SuggestedFolder {
                covered: is_covered(&folder.path),
                hidden: is_hidden(&folder.path),
                folder,
            })
            .collect(),
        drives: said
            .drives
            .into_iter()
            .map(|drive| SuggestedDrive {
                covered: is_covered(&drive.path),
                hidden: is_hidden(&drive.path),
                drive,
            })
            .collect(),
    }
}

/// What a device says, without what cannot be: the lengths and the form are the device's.
pub(super) fn sound(
    platform: Platform,
    folders: Vec<KnownFolder>,
    drives: Vec<Drive>,
) -> CommandResult {
    let fits = |path: &str| {
        path.len() <= MAX_PLACE_BYTES
            && path.split('/').count() <= MAX_PLACE_NAMES + 1
            && path
                .split('/')
                .all(|name| name.chars().count() <= MAX_FILE_NAME_CHARS)
            && validate_path(path).is_ok()
            && is_path_of(platform, path)
    };
    let mut seen = HashSet::new();
    let folders = folders
        .into_iter()
        .filter(|folder| fits(&folder.path) && seen.insert(same(&folder.path, platform)))
        .take(MAX_KNOWN_FOLDERS)
        .map(|folder| KnownFolder {
            user: plain(&folder.user),
            exclude: caches(&folder),
            ..folder
        })
        .collect();
    let mut seen = HashSet::new();
    let drives = drives
        .into_iter()
        .filter(|drive| fits(&drive.path) && seen.insert(same(&drive.path, platform)))
        .take(MAX_DRIVES)
        .map(|drive| Drive {
            label: drive
                .label
                .as_deref()
                .map(plain)
                .filter(|label| !label.is_empty()),
            // A part of it would be another drive, and no job could wait for it.
            volume: drive
                .volume
                .filter(|volume| *volume == plain(volume) && !volume.is_empty()),
            ..drive
        })
        .collect();
    CommandResult::Folders { folders, drives }
}

/// Of the patterns a device names only those for the caches of a browser: the admin takes them over
/// with one click, and others could leave out files nobody would miss before they are needed.
fn caches(folder: &KnownFolder) -> Vec<String> {
    // Signs of a pattern in the path would make it mean other folders as well.
    if folder.kind != FolderKind::Browser || folder.path.contains(['*', '?']) {
        return Vec::new();
    }
    BROWSER_CACHES
        .iter()
        .map(|cache| format!("{}/**/{cache}", folder.path))
        .filter(|pattern| {
            pattern.chars().count() <= MAX_PATTERN_CHARS && folder.exclude.contains(pattern)
        })
        .collect()
}

/// Without what is not seen, and what would show the name in another order than it has.
fn plain(name: &str) -> String {
    let turns = |letter: char| {
        matches!(letter, '\u{61c}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    name.chars()
        .filter(|letter| !letter.is_control() && !turns(*letter))
        .take(MAX_NAME_CHARS)
        .collect()
}

/// For comparing two paths by the rules of the platform.
fn same(path: &str, platform: Platform) -> String {
    match platform {
        Platform::Windows => fold_case(path),
        Platform::Macos | Platform::Linux => path.to_owned(),
    }
}

/// What a job that is on backs up, taken apart once to be compared with many folders.
struct Covering {
    platform: Platform,
    paths: Vec<Vec<Name>>,
    excludes: Vec<Pattern>,
}

/// A name of a path, or of a pattern, by the rules of the platform.
type Name = Vec<char>;

/// Read as the agent does, see its `exclude.rs`.
enum Pattern {
    /// Without a slash: a file or folder at any depth.
    Anywhere(Name),
    /// With one: the whole path.
    Whole(Vec<Step>),
}

enum Step {
    /// `**` alone between two slashes: any number of folders, also none.
    Folders,
    Name(Name),
}

impl Covering {
    /// None for a job that is off or backs up an image.
    fn of(job: &JobSettings, platform: Platform) -> Option<Self> {
        (job.enabled && job.image.is_none()).then(|| Self {
            platform,
            paths: job.paths.iter().map(|path| names(path, platform)).collect(),
            excludes: job
                .excludes
                .iter()
                .filter(|pattern| !pattern.is_empty())
                .map(|pattern| Pattern::new(pattern, platform))
                .collect(),
        })
    }

    /// Whether one of the paths is the folder or lies above it, and neither the folder nor all that
    /// is in it is left out.
    fn covers(&self, folder: &str) -> bool {
        let mut folder = names(folder, self.platform);
        let below: Vec<usize> = self
            .paths
            .iter()
            .filter(|path| folder.starts_with(path))
            .map(Vec::len)
            .collect();
        if below.is_empty() {
            return false;
        }
        folder.push(ANY_NAME.to_vec());
        // The agent goes down from the path of the job, which can be left out as well.
        let left_out = |from: usize| {
            self.excludes
                .iter()
                .any(|pattern| pattern.takes_one(&folder, from))
        };
        !below.into_iter().all(left_out)
    }
}

fn names(path: &str, platform: Platform) -> Vec<Name> {
    same(path.trim_end_matches('/'), platform)
        .split('/')
        .map(|name| name.chars().collect())
        .collect()
}

impl Pattern {
    fn new(pattern: &str, platform: Platform) -> Self {
        let pattern = match platform {
            Platform::Windows => same(&pattern.replace('\\', "/"), platform),
            Platform::Macos | Platform::Linux => pattern.to_owned(),
        };
        if !pattern.contains('/') {
            return Self::Anywhere(pattern.chars().collect());
        }
        let mut parts: Vec<Step> = pattern
            .split('/')
            .map(|part| {
                if part.len() >= 2 && part.bytes().all(|byte| byte == b'*') {
                    Step::Folders
                } else {
                    Step::Name(part.chars().collect())
                }
            })
            .collect();
        // At the end it is everything in the folder, and not the folder.
        if matches!(parts.last(), Some(Step::Folders)) {
            parts.insert(parts.len() - 1, Step::Name(vec!['*']));
        }
        Self::Whole(parts)
    }

    /// Whether it takes the path of the first `from` of these names, or one that goes on from there.
    fn takes_one(&self, names: &[Name], from: usize) -> bool {
        match self {
            Self::Anywhere(pattern) => names[from.saturating_sub(1)..]
                .iter()
                .any(|name| name_fits(pattern, name)),
            Self::Whole(parts) => takes_beginning(parts, names, from),
        }
    }
}

/// Goes over the names once, with every place in the pattern they can have led to so far: looking at
/// each of the paths by itself would take the square of their number.
fn takes_beginning(parts: &[Step], names: &[Name], from: usize) -> bool {
    // `**` can stand for no folder.
    let go_on = |at: &mut [bool]| {
        for (index, part) in parts.iter().enumerate() {
            at[index + 1] |= at[index] && matches!(part, Step::Folders);
        }
    };
    let (mut at, mut next) = (vec![false; parts.len() + 1], vec![false; parts.len() + 1]);
    at[0] = true;
    go_on(&mut at);
    for (index, name) in names.iter().enumerate() {
        next.fill(false);
        for (place, part) in parts.iter().enumerate().filter(|(place, _)| at[*place]) {
            match part {
                Step::Folders => next[place] = true,
                Step::Name(pattern) => next[place + 1] |= name_fits(pattern, name),
            }
        }
        go_on(&mut next);
        std::mem::swap(&mut at, &mut next);
        if index + 1 >= from && at[parts.len()] {
            return true;
        }
        if !at.contains(&true) {
            return false;
        }
    }
    false
}

/// Whether a pattern takes all of a name. Never goes back further than to the last `*`, so no pattern
/// takes long.
fn name_fits(pattern: &[char], name: &[char]) -> bool {
    let (mut at, mut read) = (0, 0);
    let mut last_any = None;
    loop {
        let sign = pattern.get(at);
        if sign == Some(&'*') {
            at += 1;
            if at == pattern.len() {
                return true;
            }
            last_any = Some((at, read));
            continue;
        }
        let Some(letter) = name.get(read) else {
            return sign.is_none();
        };
        if sign.is_some_and(|sign| *sign == '?' || sign == letter) {
            (at, read) = (at + 1, read + 1);
            continue;
        }
        let Some((behind, from)) = &mut last_any else {
            return false;
        };
        *from += 1;
        (at, read) = (*behind, *from);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn left_out(pattern: &str, path: &str, platform: Platform) -> bool {
        let names = names(path, platform);
        !pattern.is_empty() && Pattern::new(pattern, platform).takes_one(&names, names.len())
    }

    /// The cases of the agent's `exclude.rs` and more: both have to read a pattern alike.
    #[test]
    fn patterns_mean_what_they_mean_to_the_agent() {
        for (pattern, path, out) in [
            ("node_modules", "/a/b/node_modules", true),
            ("node_modules", "/a/node_modules2", false),
            ("*.tmp", "/a/x.tmp", true),
            ("*.tmp", "/a/x.tmp.txt", false),
            ("~?", "/a/~1", true),
            ("~?", "/a/~12", false),
            ("/home/me/cache/*", "/home/me/cache/x", true),
            ("/home/me/cache/*", "/home/me/cache/x/y", false),
            ("/home/me/cache/*", "/home/me/cache", false),
            ("/data/**/old", "/data/old", true),
            ("/data/**/old", "/data/a/b/old", true),
            ("/data/**/old", "/data/a/b/older", false),
            ("**/build", "/x/y/build", true),
            ("**/build", "/build", true),
            ("/a/**", "/a", false),
            ("/a/**", "/a/b/c", true),
            ("a[1].txt", "/d/a[1].txt", true),
            ("a[1].txt", "/d/a1.txt", false),
            ("a**b", "/d/aXXb", true),
            ("a**b", "/x/a/b", false),
            ("back\\slash", "/d/back\\slash", true),
            ("Cache", "/a/cache", false),
            ("", "/", false),
        ] {
            assert_eq!(
                left_out(pattern, path, Platform::Linux),
                out,
                "{pattern} {path}"
            );
        }
        assert!(left_out(
            r"C:\Users\*\Cache",
            "C:/users/me/cache",
            Platform::Windows
        ));
        // Nobody waits for a pattern somebody made to be slow.
        let slow = "a*".repeat(400) + "b";
        assert!(!left_out(
            &slow,
            &format!("/{}", "a".repeat(20_000)),
            Platform::Linux
        ));
    }

    fn job<T: Serialize>(paths: &[&str], excludes: &[T]) -> JobSettings {
        let job = serde_json::json!({
            "name": "j", "enabled": true, "paths": paths, "excludes": excludes, "schedules": [],
            "retention": { "keep_last": null, "keep_days": null }
        });
        serde_json::from_value(job).unwrap()
    }

    fn covered(paths: &[&str], excludes: &[&str], folder: &str, platform: Platform) -> bool {
        Covering::of(&job(paths, excludes), platform)
            .unwrap()
            .covers(folder)
    }

    #[test]
    fn a_folder_is_covered_unless_it_is_left_out_as_a_whole() {
        let pictures = |paths: &[&str], excludes: &[&str]| {
            covered(paths, excludes, "/home/me/Pictures", Platform::Linux)
        };
        for paths in [["/"], ["/home"], ["/home/me/Pictures"]] {
            assert!(pictures(&paths, &[""]), "{paths:?}");
        }
        for paths in [["/home/me/Pictures/2020"], ["/home/me/Pic"], ["/srv"]] {
            assert!(!pictures(&paths, &[]), "{paths:?}");
        }
        for part in [
            "*.jpg",
            "/home/me/Pictures/old",
            "Documents",
            "cache*",
            "*k*",
        ] {
            assert!(pictures(&["/home/me"], &[part]), "{part}");
        }
        for whole in [
            "Pictures",
            "home",
            "/home/me/Pictures",
            "/home/me/*",
            "/home/me/Pictures/*",
            "/home/me/Pictures/**",
            "/home/**/*",
            "**/Pictures",
            "*",
        ] {
            assert!(!pictures(&["/home"], &[whole]), "{whole}");
        }
        assert!(covered(
            &["c:/USERS"],
            &[],
            "C:/Users/me/Documents",
            Platform::Windows
        ));
        assert!(covered(&["D:"], &["RECYCLER"], "D:", Platform::Windows));
        assert!(!covered(&["D:/a"], &[], "D:", Platform::Windows));
    }

    /// A stolen token must not keep the server busy: as much as a device can say, in one second.
    #[test]
    fn the_longest_paths_are_compared_at_once() {
        for (root, platform) in [("/home", Platform::Linux), ("C:/home", Platform::Windows)] {
            let long = |index: usize, names: usize, letters: usize| {
                let name = format!("/{}", "a".repeat(letters));
                format!("{root}/{index:03}{}", name.repeat(names))
            };
            // Longer or deeper than anything on a real drive.
            let beyond = [(2, 2100), (64, 1), (16_000, 1), (1, 300)];
            let beyond = beyond.map(|(names, letters)| long(0, names, letters));
            let said = sound(
                platform,
                beyond
                    .clone()
                    .map(|path| known(FolderKind::Pictures, &path))
                    .into(),
                beyond.map(|path| drive(&path)).into(),
            );
            let CommandResult::Folders { folders, drives } = said else {
                panic!("{said:?}");
            };
            assert_eq!((folders.len(), drives.len()), (0, 0));

            let most = 62;
            let paths = |count: usize| (0..count).map(|index| long(index, most, 64));
            let said = sound(
                platform,
                paths(MAX_KNOWN_FOLDERS)
                    .map(|path| known(FolderKind::Pictures, &path))
                    .collect(),
                paths(MAX_DRIVES).map(|path| drive(&path)).collect(),
            );
            let CommandResult::Folders { folders, drives } = said else {
                panic!("{said:?}");
            };
            assert_eq!(
                (folders.len(), drives.len()),
                (MAX_KNOWN_FOLDERS, MAX_DRIVES)
            );
            let job = job(
                &[root],
                &(0..8)
                    .map(|index| format!("{root}/**/a*/**/{index}"))
                    .collect::<Vec<_>>(),
            );
            let begin = Instant::now();
            let said = Said { folders, drives };
            let shown = compared(said, 1, &HashSet::new(), &[job], platform);
            let took = begin.elapsed();
            assert!(shown.folders.iter().all(|folder| folder.covered));
            assert!(shown.drives.iter().all(|drive| drive.covered));
            assert!(took < Duration::from_secs(1), "{platform:?}: {took:?}");
        }
    }

    /// The admin takes the patterns over with one click, so none may leave out what matters.
    #[test]
    fn only_the_caches_of_a_browser_are_left_out() {
        let path = "/home/me/.mozilla";
        let exclude = |kind: FolderKind, path: &str, patterns: &[&str]| {
            let folder = KnownFolder {
                exclude: patterns.iter().map(|&pattern| pattern.into()).collect(),
                ..known(kind, path)
            };
            match sound(Platform::Linux, vec![folder], Vec::new()) {
                CommandResult::Folders { mut folders, .. } => folders.remove(0).exclude,
                other => panic!("{other:?}"),
            }
        };
        let caches = [
            "/home/me/.mozilla/**/cache2",
            "/home/me/.mozilla/**/Code Cache",
        ];
        let all = [
            "*.docx",
            "*",
            caches[0],
            "/home/me/.mozilla/**",
            "/home/me/.mozilla/**/*",
            "/home/me/.mozilla/**/Documents",
            "/home/me/.mozilla/cache2",
            "/home/me/**/cache2",
            "cache2",
            caches[1],
            caches[0],
        ];
        let mut kept = exclude(FolderKind::Browser, path, &all);
        kept.sort_unstable();
        assert_eq!(kept, [caches[1], caches[0]]);
        assert!(exclude(FolderKind::Documents, path, &all).is_empty());
        // The path is a part of the pattern, and would be one itself.
        for path in ["/home/**", "/home/?"] {
            let pattern = format!("{path}/**/cache2");
            assert!(exclude(FolderKind::Browser, path, &[&pattern]).is_empty());
        }
    }

    /// A sign that turns the direction of writing shows another name than the one it is.
    #[test]
    fn names_are_shown_as_they_are() {
        let signs = "\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\
                     \u{2066}\u{2067}\u{2068}\u{2069}";
        let folder = KnownFolder {
            user: format!("{signs}ni{signs}mda"),
            ..known(FolderKind::Documents, "/home/me")
        };
        let label = |label: &str| Drive {
            label: Some(label.into()),
            volume: Some(format!("7a{signs}")),
            ..drive(&format!("/{}", label.len()))
        };
        let drives = vec![label(&format!("{signs}Fotos \u{5d0}")), label(signs)];
        let said = sound(Platform::Linux, vec![folder], drives);
        let CommandResult::Folders { folders, drives } = said else {
            panic!("{said:?}");
        };
        assert_eq!(folders[0].user, "nimda");
        assert_eq!(drives[0].label.as_deref(), Some("Fotos \u{5d0}"));
        assert_eq!((&drives[1].label, &drives[1].volume), (&None, &None));
    }

    fn known(kind: FolderKind, path: &str) -> KnownFolder {
        KnownFolder {
            kind,
            path: path.into(),
            user: "me".into(),
            exclude: Vec::new(),
        }
    }

    fn drive(path: &str) -> Drive {
        Drive {
            path: path.into(),
            label: None,
            volume: None,
            removable: true,
            system: false,
            size: 1,
            free: 1,
        }
    }

    #[test]
    fn what_a_device_says_is_cut_to_what_can_be() {
        let folder = |path: &str| KnownFolder {
            user: format!("me\n{}", "x".repeat(500)),
            ..known(FolderKind::Documents, path)
        };
        let drive = |path: &str, volume: &str| Drive {
            label: Some("\u{7}".into()),
            volume: Some(volume.into()),
            ..drive(path)
        };
        let paths = ["C:/a", "c:/A", "/home/me", "C:/../a", "C:/b"];
        let said = sound(
            Platform::Windows,
            paths.map(folder).into(),
            vec![
                drive("D:", "7a1b"),
                drive("E:", &"x".repeat(201)),
                drive("d:", "1"),
            ],
        );
        let CommandResult::Folders { folders, drives } = said else {
            panic!("{said:?}");
        };
        let kept: Vec<&str> = folders.iter().map(|folder| folder.path.as_str()).collect();
        assert_eq!(kept, ["C:/a", "C:/b"]);
        assert!(folders[0].user.starts_with("mexx") && folders[0].user.len() == MAX_NAME_CHARS);
        let volumes: Vec<_> = drives.iter().map(|drive| drive.volume.as_deref()).collect();
        assert_eq!(volumes, [Some("7a1b"), None]);
        assert_eq!(drives[0].label, None);
        let many = (0..600)
            .map(|index| folder(&format!("C:/{index}")))
            .collect();
        let CommandResult::Folders { folders, .. } = sound(Platform::Windows, many, Vec::new())
        else {
            panic!();
        };
        assert_eq!(folders.len(), MAX_KNOWN_FOLDERS);
    }
}
