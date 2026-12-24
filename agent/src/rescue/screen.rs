//! What the console shows and what is typed at it, without the console itself. Everything that is
//! drawn goes through [`clean`], so no name from the server or from a disk can move the cursor,
//! hide text or turn it around.

use std::time::Duration;

/// A frame of the program: some text, maybe a list to choose from, more text, and the keys.
#[derive(Debug, Clone, Default)]
pub struct Screen {
    pub title: String,
    pub above: Vec<Line>,
    pub list: Option<List>,
    pub below: Vec<Line>,
    pub keys: String,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub text: String,
    /// Stands out: a warning or an error.
    pub strong: bool,
}

#[derive(Debug, Clone)]
pub struct List {
    /// The text and whether it can be taken.
    pub items: Vec<(String, bool)>,
    pub chosen: usize,
}

impl Screen {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    pub fn say(mut self, text: impl Into<String>) -> Self {
        self.above.push(Line::plain(text));
        self
    }

    pub fn warn(mut self, text: impl Into<String>) -> Self {
        self.above.push(Line::strong(text));
        self
    }
}

impl Line {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            strong: false,
        }
    }

    pub fn strong(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            strong: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Backspace,
    /// Also Ctrl+C.
    Escape,
    Char(char),
}

pub trait Term {
    /// Forgets what was typed ahead: what answers a question is typed after it was seen.
    fn flush(&mut self);

    /// Columns and rows.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn size(&self) -> (usize, usize);

    fn draw(&mut self, screen: &Screen);

    /// The next key; `None` when `wait` passed without one. Without `wait` it blocks.
    fn key(&mut self, wait: Option<Duration>) -> Option<Key>;
}

/// Characters that are not seen but change what is: controls, direction marks, joiners and tags.
fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

/// Text from elsewhere, made fit to be shown.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !invisible(*c)).collect()
}

/// The columns a character takes: two for those of East Asian writing and pictures.
fn width_of(c: char) -> usize {
    match c {
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{303e}'
        | '\u{3041}'..='\u{33ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe4f}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{1f300}'..='\u{1f64f}'
        | '\u{1f900}'..='\u{1f9ff}'
        | '\u{20000}'..='\u{3fffd}' => 2,
        _ => 1,
    }
}

pub fn columns_of(text: &str) -> usize {
    text.chars().map(width_of).sum()
}

/// How much of `text` fits into `columns`.
fn fitting(text: impl Iterator<Item = char>, columns: usize) -> usize {
    let mut used = 0;
    text.take_while(|c| {
        used += width_of(*c);
        used <= columns
    })
    .count()
}

/// A name from the server or from a disk for a line it shares: runs of white space are one, and it
/// is cut in the middle to `columns`, so that its end stays in sight.
pub fn name(text: &str, columns: usize) -> String {
    let words: Vec<String> = text.split_whitespace().map(clean).collect();
    let text = words.join(" ");
    if columns_of(&text) <= columns {
        return text;
    }
    let chars: Vec<char> = text.chars().collect();
    let room = columns.saturating_sub(3);
    let end = fitting(chars.iter().rev().copied(), room / 2);
    let start = fitting(chars.iter().copied(), room - room / 2);
    let start: String = chars[..start].iter().collect();
    let end: String = chars[chars.len() - end..].iter().collect();
    format!("{start}...{end}")
}

/// Breaks at spaces; a word longer than a line is cut.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for word in clean(text).split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        let mut long = word.iter().copied().map(width_of).sum::<usize>();
        if used > 0 && used + 1 + long > width {
            lines.push(String::new());
            used = 0;
        }
        while long > width - used {
            let rest = word.split_off(fitting(word.iter().copied(), width - used));
            if let Some(line) = lines.last_mut() {
                line.extend(&word);
            }
            word = rest;
            long = word.iter().copied().map(width_of).sum();
            lines.push(String::new());
            used = 0;
        }
        if let Some(line) = lines.last_mut() {
            if used > 0 {
                line.push(' ');
                used += 1;
            }
            line.extend(&word);
            used += long;
        }
    }
    lines
}

fn cut(text: &str, width: usize) -> String {
    let text = clean(text);
    if columns_of(&text) <= width {
        return text;
    }
    let fits = fitting(text.chars(), width.saturating_sub(3));
    let mut short: String = text.chars().take(fits).collect();
    short.push_str("...");
    short
}

/// A row of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub look: Look,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Plain,
    Title,
    Strong,
    Chosen,
    Dim,
}

/// The frame as rows of at most `columns` characters, exactly `rows` of them. A list is shortened
/// to the room the text leaves, around the chosen entry.
pub fn layout(screen: &Screen, columns: usize, rows: usize) -> Vec<Row> {
    let width = columns.saturating_sub(4).clamp(20, 96);
    let row = |text: String, look| Row { text, look };
    let text = |lines: &[Line]| -> Vec<Row> {
        let mut out = Vec::new();
        for line in lines {
            let look = if line.strong {
                Look::Strong
            } else {
                Look::Plain
            };
            out.extend(
                wrap(&line.text, width)
                    .into_iter()
                    .map(|t| row(format!("  {t}"), look)),
            );
        }
        out
    };
    let mut frame = vec![
        row(
            cut(&format!("  Hangar Backup | {}", screen.title), columns),
            Look::Title,
        ),
        row(String::new(), Look::Plain),
    ];
    let keys: Vec<Row> = wrap(&screen.keys, width)
        .into_iter()
        .map(|t| row(format!("  {t}"), Look::Dim))
        .collect();
    let below = text(&screen.below);
    frame.extend(text(&screen.above));
    if let Some(list) = &screen.list {
        if !screen.above.is_empty() {
            frame.push(row(String::new(), Look::Plain));
        }
        let taken = frame.len() + below.len() + keys.len() + 2;
        let room = rows.saturating_sub(taken).max(3);
        let first = if list.items.len() <= room {
            0
        } else {
            list.chosen
                .saturating_sub(room / 2)
                .min(list.items.len() - room)
        };
        for (number, (item, open)) in list.items.iter().enumerate().skip(first).take(room) {
            let chosen = number == list.chosen;
            let mark = if chosen { "> " } else { "  " };
            let look = match (chosen, open) {
                (true, _) => Look::Chosen,
                (false, true) => Look::Plain,
                (false, false) => Look::Dim,
            };
            frame.push(row(format!("  {mark}{}", cut(item, width - 2)), look));
        }
    }
    if !below.is_empty() {
        frame.push(row(String::new(), Look::Plain));
        frame.extend(below);
    }
    frame.truncate(rows.saturating_sub(keys.len()));
    frame.resize(
        rows.saturating_sub(keys.len()),
        row(String::new(), Look::Plain),
    );
    frame.extend(keys);
    frame
}

/// The frame as ANSI sequences for a console. Drawn over the last one, without flicker.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn ansi(screen: &Screen, columns: usize, rows: usize) -> String {
    let mut out = String::from("\x1b[?25l\x1b[H");
    for (number, row) in layout(screen, columns, rows).iter().enumerate() {
        let style = match row.look {
            Look::Plain => "0",
            Look::Title => "0;1;37;44",
            Look::Strong => "0;1;33",
            Look::Chosen => "0;7",
            Look::Dim => "0;36",
        };
        if number > 0 {
            out.push_str("\r\n");
        }
        out.push_str(&format!("\x1b[{style}m{}\x1b[K\x1b[0m", row.text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_seen_is_not_drawn() {
        let hostile = "a\x1b[2Jb\u{202e}c\u{2066}d\u{2069}e\u{200b}f\u{200f}g\u{feff}h\r\ni";
        assert_eq!(clean(hostile), "a[2Jbcdefghi");
        let mut screen = Screen::new(hostile).say(hostile);
        screen.list = Some(List {
            items: vec![(hostile.into(), true)],
            chosen: 0,
        });
        let drawn = layout(&screen, 80, 25);
        assert!(drawn
            .iter()
            .all(|row| row.text.chars().all(|c| !invisible(c))));
    }

    #[test]
    fn a_frame_fits_80_by_25_and_keeps_the_chosen_entry_and_the_keys_in_sight() {
        let mut screen = Screen::new("Title")
            .say("word ".repeat(40))
            .say("x".repeat(200));
        screen.list = Some(List {
            items: (0..60).map(|n| (format!("entry {n}"), true)).collect(),
            chosen: 45,
        });
        screen.keys = "keys".into();
        let drawn = layout(&screen, 80, 25);
        assert_eq!(drawn.len(), 25);
        assert!(drawn.iter().all(|row| row.text.chars().count() <= 80));
        assert!(drawn.iter().any(|row| row.text.ends_with("> entry 45")));
        assert_eq!(drawn[24].text, "  keys");
    }

    #[test]
    fn a_name_takes_one_line_and_wide_letters_two_columns() {
        let spaces = format!("PC{}Disk: /dev/sdb", " \u{3000}".repeat(60));
        assert_eq!(name(&spaces, 40), "PC Disk: /dev/sdb");
        let long = name(&format!("{}TAIL", "x".repeat(100)), 20);
        assert_eq!(columns_of(&long), 20);
        assert!(long.ends_with("TAIL"), "{long}");
        let wide = Screen::new("x").say("\u{5099}".repeat(100));
        assert!(layout(&wide, 80, 25)
            .iter()
            .all(|row| columns_of(&row.text) <= 80));
    }
}
