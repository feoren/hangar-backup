//! Exclude patterns of a job, read alike by the agent and the server: `*` (not across `/`), `**`
//! alone between two slashes (any number of folders, also none) and `?` (one character). A pattern
//! without a slash names a file or folder at any depth, one with a slash is matched against the
//! whole path. Everything else is literal, `[`, `{` and `\` included. Windows ignores case, and reads
//! `\` as `/`.

use crate::agent::Platform;
use crate::fold_case;

/// A name of a path, or of a pattern, by the rules of the platform.
pub type Name = Vec<char>;

#[derive(Debug)]
enum Step {
    /// `**` alone between two slashes.
    Folders,
    Name(Name),
}

/// The patterns of a job, taken apart once to be compared with many paths.
#[derive(Debug)]
pub struct Excludes {
    platform: Platform,
    /// Without a slash: a file or folder at any depth.
    anywhere: Vec<Name>,
    /// With one: the whole path.
    whole: Vec<Vec<Step>>,
}

impl Excludes {
    /// An empty pattern excludes nothing.
    pub fn new(patterns: &[String], platform: Platform) -> Self {
        let mut excludes = Self {
            platform,
            anywhere: Vec::new(),
            whole: Vec::new(),
        };
        for pattern in patterns.iter().filter(|pattern| !pattern.is_empty()) {
            let pattern = match platform {
                Platform::Windows => fold_case(&pattern.replace('\\', "/")),
                Platform::Macos | Platform::Linux => pattern.clone(),
            };
            if pattern.contains('/') {
                excludes.whole.push(steps(&pattern));
            } else {
                excludes.anywhere.push(pattern.chars().collect());
            }
        }
        excludes
    }

    /// Whether one of them takes this file or folder: `path` in the protocol's form, `name` its last
    /// part.
    pub fn matches(&self, name: &str, path: &str) -> bool {
        if !self.anywhere.is_empty() {
            let name = letters(name, self.platform);
            if self
                .anywhere
                .iter()
                .any(|pattern| name_fits(pattern, &name))
            {
                return true;
            }
        }
        if self.whole.is_empty() {
            return false;
        }
        let names = split_path(path, self.platform);
        self.whole
            .iter()
            .any(|steps| takes_beginning(steps, &names, names.len()))
    }

    /// Whether one pattern takes the path of the first `from` of these names (see [`split_path`]), or
    /// one that goes on from there.
    pub fn match_from(&self, names: &[Name], from: usize) -> bool {
        let last = names.get(from.saturating_sub(1)..).unwrap_or_default();
        self.anywhere
            .iter()
            .any(|pattern| last.iter().any(|name| name_fits(pattern, name)))
            || self
                .whole
                .iter()
                .any(|steps| takes_beginning(steps, names, from))
    }
}

/// The names of a path in the protocol's form, by the rules of the platform. The first one of a path
/// that begins with a slash is empty.
pub fn split_path(path: &str, platform: Platform) -> Vec<Name> {
    path.trim_end_matches('/')
        .split('/')
        .map(|name| letters(name, platform))
        .collect()
}

fn letters(name: &str, platform: Platform) -> Name {
    match platform {
        Platform::Windows => fold_case(name).chars().collect(),
        Platform::Macos | Platform::Linux => name.chars().collect(),
    }
}

fn steps(pattern: &str) -> Vec<Step> {
    let mut steps: Vec<Step> = pattern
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
    if matches!(steps.last(), Some(Step::Folders)) {
        steps.insert(steps.len() - 1, Step::Name(vec!['*']));
    }
    steps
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

    /// Asks both ways: the agent has a name and a path, the server the names of a path.
    fn left_out(pattern: &str, path: &str, platform: Platform) -> bool {
        let excludes = Excludes::new(&[pattern.to_owned()], platform);
        let names = split_path(path, platform);
        let hit = excludes.matches(path.rsplit('/').next().unwrap(), path);
        assert_eq!(hit, excludes.match_from(&names, names.len()), "{pattern}");
        hit
    }

    #[test]
    fn a_pattern_takes_what_it_says() {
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
            // One character, however many bytes it takes.
            ("?.txt", "/a/\u{e4}.txt", true),
            ("/a/?", "/a/\u{1f600}", true),
            ("?", "/a/\u{e4}\u{e4}", false),
            ("{x,y}", "/d/{x,y}", true),
            ("{x,y}", "/d/x", false),
            ("100%", "/d/100%", true),
            ("/a/**/**", "/a/b", true),
            ("", "/", false),
        ] {
            assert_eq!(
                left_out(pattern, path, Platform::Linux),
                out,
                "{pattern} {path}"
            );
        }
    }

    #[test]
    fn windows_ignores_case_and_reads_a_backslash_as_a_slash() {
        for (pattern, path, out) in [
            ("Cache", "C:/a/cache", true),
            (r"C:\Temp\*", "C:/temp/x", true),
            (r"C:\Users\*\Cache", "C:/users/me/cache", true),
            ("\u{c4}rger", "C:/\u{e4}RGER", true),
            // Two names there.
            ("stra\u{df}e", "C:/STRASSE", false),
        ] {
            assert_eq!(
                left_out(pattern, path, Platform::Windows),
                out,
                "{pattern} {path}"
            );
        }
        assert!(!left_out("Cache", "/a/cache", Platform::Macos));
    }

    #[test]
    fn no_pattern_excludes_nothing() {
        assert!(!Excludes::new(&[], Platform::Linux).matches("a", "/a"));
    }

    /// Nobody waits for a pattern somebody made to be slow.
    #[test]
    fn no_pattern_takes_long() {
        let begin = Instant::now();
        let slow = "a*".repeat(400) + "b";
        let path = format!("/{}", "a".repeat(20_000));
        assert!(!left_out(&slow, &path, Platform::Linux));
        let deep = "/a".repeat(2_000);
        assert!(!left_out(
            &("**/a/".repeat(150) + "b"),
            &deep,
            Platform::Linux
        ));
        let took = begin.elapsed();
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}
