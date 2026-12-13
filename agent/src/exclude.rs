//! Exclude patterns of a job: `*` (not across `/`), `**` (across folders) and `?`. A pattern
//! without a slash names a file or folder at any depth, one with a slash is matched against the
//! whole path. Everything else is literal, `[`, `{` and `\` included. Windows ignores case.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

#[derive(Debug, thiserror::Error)]
#[error("an exclude pattern is not usable")]
pub struct ExcludeError;

#[derive(Debug)]
pub struct Excludes {
    by_name: GlobSet,
    by_path: GlobSet,
}

impl Excludes {
    pub fn new(patterns: &[String]) -> Result<Self, ExcludeError> {
        let mut by_name = GlobSetBuilder::new();
        let mut by_path = GlobSetBuilder::new();
        for pattern in patterns.iter().filter(|pattern| !pattern.is_empty()) {
            let pattern = if cfg!(windows) {
                pattern.replace('\\', "/")
            } else {
                pattern.clone()
            };
            let glob = GlobBuilder::new(&escape(&pattern))
                .literal_separator(true)
                .backslash_escape(true)
                .case_insensitive(cfg!(windows))
                .build()
                .map_err(|_| ExcludeError)?;
            if pattern.contains('/') {
                by_path.add(glob);
            } else {
                by_name.add(glob);
            }
        }
        Ok(Self {
            by_name: by_name.build().map_err(|_| ExcludeError)?,
            by_path: by_path.build().map_err(|_| ExcludeError)?,
        })
    }

    /// `path` in the protocol's form, `name` its last part.
    pub fn matches(&self, name: &str, path: &str) -> bool {
        self.by_name.is_match(name) || self.by_path.is_match(path)
    }
}

/// Turns a pattern into one globset reads as described above: its other special characters are
/// escaped, and a `**` that is not a part of its own becomes a plain `*`, which globset refuses.
fn escape(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                let start = i;
                while chars.get(i) == Some(&'*') {
                    i += 1;
                }
                let alone = (start == 0 || chars[start - 1] == '/')
                    && chars.get(i).is_none_or(|next| *next == '/');
                out.push_str(if i - start >= 2 && alone { "**" } else { "*" });
                continue;
            }
            c @ ('[' | ']' | '{' | '}' | '\\') => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn excludes(patterns: &[&str]) -> Excludes {
        let patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
        Excludes::new(&patterns).unwrap()
    }

    fn hit(excludes: &Excludes, path: &str) -> bool {
        excludes.matches(crate::paths::file_name(path), path)
    }

    #[test]
    fn a_name_matches_at_any_depth() {
        let e = excludes(&["node_modules", "*.tmp", "~?"]);
        assert!(hit(&e, "/a/b/node_modules"));
        assert!(hit(&e, "/node_modules"));
        assert!(hit(&e, "/a/x.tmp"));
        assert!(hit(&e, "/a/~1"));
        assert!(!hit(&e, "/a/node_modules2"));
        assert!(!hit(&e, "/a/x.tmp.txt"));
        assert!(!hit(&e, "/a/~12"));
    }

    #[test]
    fn a_pattern_with_a_slash_matches_the_whole_path() {
        let e = excludes(&["/home/me/cache/*", "/data/**/old", "**/build"]);
        assert!(hit(&e, "/home/me/cache/x"));
        assert!(!hit(&e, "/home/me/cache/x/y"));
        assert!(!hit(&e, "/home/me/cache"));
        assert!(hit(&e, "/data/old"));
        assert!(hit(&e, "/data/a/b/old"));
        assert!(!hit(&e, "/data/a/b/older"));
        assert!(hit(&e, "/x/y/build"));
        assert!(hit(&e, "/build"));
    }

    #[test]
    fn other_special_characters_are_literal() {
        let e = excludes(&["a[1].txt", "{x,y}", "a**b", "100%"]);
        assert!(hit(&e, "/d/a[1].txt"));
        assert!(!hit(&e, "/d/a1.txt"));
        assert!(hit(&e, "/d/{x,y}"));
        assert!(!hit(&e, "/d/x"));
        // A `**` inside a name is a plain `*`: it does not cross a slash.
        assert!(hit(&e, "/d/aXXb"));
        assert!(!hit(&e, "/x/a/b"));
        assert!(hit(&e, "/d/100%"));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_is_literal_outside_windows() {
        assert!(hit(&excludes(&["back\\slash"]), "/d/back\\slash"));
    }

    #[cfg(not(windows))]
    #[test]
    fn case_matters_outside_windows() {
        assert!(!hit(&excludes(&["Cache"]), "/a/cache"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_ignores_case() {
        assert!(hit(&excludes(&["Cache"]), "C:/a/cache"));
        assert!(hit(&excludes(&["C:\\Temp\\*"]), "C:/temp/x"));
    }

    #[test]
    fn no_pattern_excludes_nothing() {
        assert!(!hit(&excludes(&[]), "/a"));
    }
}
