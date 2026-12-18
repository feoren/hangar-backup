//! The name of a copy that "keep both" puts beside a file that is there already, such as
//! `Report (restored 2026-12-17).docx`. The server and the agent both use it: the server checks
//! what the web interface sent, the agent builds the names and checks the order once more.

/// What most file systems allow for one name. Windows counts 255 UTF-16 units and Linux and macOS
/// 255 bytes of UTF-8; the bytes are never fewer than the units, so this fits all of them.
pub const MAX_NAME_BYTES: usize = 255;
/// Of the text in the brackets; a label of the interface and the date fit easily.
pub const MAX_COPY_SUFFIX_CHARS: usize = 48;
/// The label alone, a word in the language of the interface.
pub const MAX_COPY_LABEL_CHARS: usize = 24;
/// The most numbers one name is tried with; then the file is reported as not restored.
pub const MAX_COPIES: u32 = 1000;
/// Longer than this, what follows the last dot is no extension but part of the name.
const MAX_EXTENSION_BYTES: usize = 16;

/// Letters that show nothing: they pass for letters but fill a place with blank, so a name could
/// look like another one. The Hangul fillers are the only such letters.
const FILLERS: [char; 4] = ['\u{115F}', '\u{1160}', '\u{3164}', '\u{FFA0}'];

/// Whether `text` can stand in brackets in a name on every system: letters, digits, spaces and
/// hyphens, no space at either end and none twice, nothing that shows as blank. Nothing in it can
/// end a name, climb out of a folder or mean something to Windows.
fn is_plain(text: &str, max_chars: usize) -> bool {
    let chars = text.chars().count();
    let allowed = |c: char| (c.is_alphanumeric() && !FILLERS.contains(&c)) || c == ' ' || c == '-';
    (1..=max_chars).contains(&chars)
        && text.chars().all(allowed)
        && !text.starts_with([' ', '-'])
        && !text.ends_with([' ', '-'])
        && !text.contains("  ")
}

/// The word of a copy's name, for example `restored`.
pub fn is_copy_label(label: &str) -> bool {
    is_plain(label, MAX_COPY_LABEL_CHARS)
}

/// The whole text in the brackets, for example `restored 2026-12-17`.
pub fn is_copy_suffix(suffix: &str) -> bool {
    is_plain(suffix, MAX_COPY_SUFFIX_CHARS)
}

/// The text in the brackets: `label` and the day, which counts from 1970-01-01.
pub fn copy_suffix(label: &str, day: i64) -> String {
    let (year, month, date) = civil(day);
    format!("{label} {year:04}-{month:02}-{date:02}")
}

/// A day since 1970-01-01 as year, month and day of the proleptic Gregorian calendar.
fn civil(day: i64) -> (i64, u32, u32) {
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let date = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, date)
}

/// Where the extension of `name` begins; the end of the name when it has none. A leading dot
/// makes a hidden file, not an extension, and `.tar.gz` counts as one.
fn extension_start(name: &str) -> usize {
    let Some(dot) = name.rfind('.').filter(|dot| *dot > 0) else {
        return name.len();
    };
    let extension = &name[dot..];
    if extension.len() > MAX_EXTENSION_BYTES || extension.contains(' ') {
        return name.len();
    }
    let stem = &name[..dot];
    match stem.len() >= 4 && stem[stem.len() - 4..].eq_ignore_ascii_case(".tar") {
        true => dot - 4,
        false => dot,
    }
}

/// The `number`th try for the name of a copy of `name`, counting from 1: `Report (restored
/// 2026-12-17).docx`, then `Report (restored 2026-12-17) (2).docx`. The name is cut in front of
/// its extension where it would be too long, so it always fits a name and never changes the
/// folder, the extension or the brackets. `suffix` must pass [`is_copy_suffix`].
pub fn copy_name(name: &str, suffix: &str, number: u32) -> String {
    let split = extension_start(name);
    let (stem, extension) = name.split_at(split);
    let counter = match number {
        0 | 1 => String::new(),
        number => format!(" ({number})"),
    };
    let tail = format!(" ({suffix}){counter}{extension}");
    let room = MAX_NAME_BYTES.saturating_sub(tail.len());
    let mut end = stem.len().min(room);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    // A cut inside the name would leave a dot or space in front of the bracket otherwise.
    let stem = stem[..end].trim_end_matches([' ', '.']);
    format!("{stem}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_become_dates() {
        for (day, date) in [
            (0, "1970-01-01"),
            (-1, "1969-12-31"),
            (10_957, "2000-01-01"),
            (11_016, "2000-02-29"),
            (11_017, "2000-03-01"),
            (20_804, "2026-12-17"),
            (20_819, "2027-01-01"),
        ] {
            assert_eq!(
                copy_suffix("restored", day),
                format!("restored {date}"),
                "{day}"
            );
        }
    }

    #[test]
    fn a_copy_keeps_its_extension_and_counts_up() {
        let suffix = "restored 2026-12-17";
        for (name, first, second) in [
            (
                "Report.docx",
                "Report (restored 2026-12-17).docx",
                "Report (restored 2026-12-17) (2).docx",
            ),
            (
                "archive.tar.gz",
                "archive (restored 2026-12-17).tar.gz",
                "archive (restored 2026-12-17) (2).tar.gz",
            ),
            (
                ".bashrc",
                ".bashrc (restored 2026-12-17)",
                ".bashrc (restored 2026-12-17) (2)",
            ),
            (
                "notes",
                "notes (restored 2026-12-17)",
                "notes (restored 2026-12-17) (2)",
            ),
            (
                "a.b c",
                "a.b c (restored 2026-12-17)",
                "a.b c (restored 2026-12-17) (2)",
            ),
        ] {
            assert_eq!(copy_name(name, suffix, 1), first, "{name}");
            assert_eq!(copy_name(name, suffix, 2), second, "{name}");
        }
    }

    #[test]
    fn a_copy_of_a_long_name_still_fits() {
        let suffix = "wiederhergestellt 2026-12-17";
        let longest = [
            "x".repeat(255),
            format!("{}.docx", "ä".repeat(125)),
            format!("{}.{}", "名".repeat(80), "tar.gz"),
            format!("{} .txt", "y".repeat(240)),
            format!("{}...{}", "z".repeat(230), ".md"),
            "e".repeat(251) + ".txt",
        ];
        for name in longest {
            for number in [1, 2, 999, 1000] {
                let copy = copy_name(&name, suffix, number);
                assert!(copy.len() <= MAX_NAME_BYTES, "{} bytes", copy.len());
                assert!(copy.contains(" (wiederhergestellt 2026-12-17)"));
                assert!(!copy.ends_with([' ', '.']));
                assert!(!copy.contains(['/', '\\', '\0']));
                let extension = &name[extension_start(&name)..];
                assert!(copy.ends_with(extension), "{copy}");
            }
        }
    }

    #[test]
    fn only_plain_words_pass() {
        for good in ["restored", "wiederhergestellt", "已恢复", "ré-tabli", "a b"] {
            assert!(is_copy_label(good), "{good}");
        }
        let long = "x".repeat(MAX_COPY_LABEL_CHARS + 1);
        for bad in [
            "",
            " a",
            "a ",
            "a  b",
            "-a",
            "a-",
            "a/b",
            "a\\b",
            "..",
            "a.b",
            "a(b)",
            "a\nb",
            "a:b",
            "CON.",
            "a\0",
            "a\u{3164}b",
            "\u{115F}",
            "a\u{200B}b",
            "a\u{202E}b",
            "a\u{2800}",
            &long,
        ] {
            assert!(!is_copy_label(bad), "{bad:?}");
        }
        assert!(is_copy_suffix("restored 2026-12-17"));
        assert!(!is_copy_suffix(&"x".repeat(MAX_COPY_SUFFIX_CHARS + 1)));
    }
}
