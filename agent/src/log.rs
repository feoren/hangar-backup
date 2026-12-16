//! What the agent says about its work, without names of files. On the terminal it goes to stderr,
//! which systemd keeps; a service on Windows and macOS writes a file.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use jiff::Timestamp;

/// Then the file becomes the old one, and the one before that goes.
const MAX_BYTES: u64 = 1024 * 1024;

static FILE: OnceLock<Mutex<LogFile>> = OnceLock::new();

struct LogFile {
    path: PathBuf,
    max_bytes: u64,
}

impl LogFile {
    fn write(&self, line: &str) -> io::Result<()> {
        if fs::metadata(&self.path).is_ok_and(|file| file.len() >= self.max_bytes) {
            fs::rename(&self.path, self.path.with_added_extension("old"))?;
        }
        let mut file = File::options().create(true).append(true).open(&self.path)?;
        writeln!(file, "{:.0} {line}", Timestamp::now())
    }
}

/// From now on everything goes to this file.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn to_file(path: &Path) {
    let file = LogFile {
        path: path.to_owned(),
        max_bytes: MAX_BYTES,
    };
    // Only the service calls this, once.
    let _ = FILE.set(Mutex::new(file));
}

pub fn log(line: String) {
    match FILE.get() {
        None => eprintln!("hangar-backup-agent: {line}"),
        Some(file) => {
            // With a full disk there is nobody left to tell.
            let _ = file
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write(&line);
        }
    }
}

/// Something tried again and again: the same failure is told once and not every time.
pub struct Trouble {
    what: &'static str,
    last: Option<String>,
}

impl Trouble {
    pub const fn new(what: &'static str) -> Self {
        Self { what, last: None }
    }

    /// Returns whether there was something to tell.
    pub fn note(&mut self, result: io::Result<()>) -> bool {
        let now = result.err().map(|error| error.to_string());
        let news = now.is_some() && now != self.last;
        if let Some(error) = now.as_ref().filter(|_| news) {
            log(format!("{}: {error}", self.what));
        }
        self.last = now;
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn the_file_does_not_grow_for_ever() {
        let dir = TempDir::new("log");
        let log = LogFile {
            path: dir.path().join("agent.log"),
            max_bytes: 100,
        };
        for n in 0..20 {
            log.write(&format!("line {n}")).unwrap();
        }
        let text = fs::read_to_string(&log.path).unwrap();
        assert!(
            text.ends_with(" line 19\n") && text.starts_with("20"),
            "{text}"
        );
        assert!(text.len() < 200);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn the_same_failure_is_told_once() {
        let mut trouble = Trouble::new("test");
        let full = || Err(io::ErrorKind::StorageFull.into());
        assert!(!trouble.note(Ok(())));
        assert!(trouble.note(full()));
        assert!(!trouble.note(full()));
        assert!(trouble.note(Err(io::ErrorKind::PermissionDenied.into())));
        assert!(!trouble.note(Ok(())));
        assert!(trouble.note(full()));
    }
}
