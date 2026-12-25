//! What a run counts and reports while it works: read by the progress task, written by the
//! walker and the uploader.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::agent::{CommandResult, Counted};
use hangar_backup_protocol::{reason, Reason, RunStats, Warning, MAX_WARNINGS};

/// Whether the reason says that a whole path of the job is not in the backup. The server keeps the
/// last backup of that path only when it is told.
fn lacks_path(code: &str) -> bool {
    reason::WITHOUT_A_PATH.contains(&code)
}

#[derive(Default)]
pub struct Shared {
    /// The paths of the job.
    tops: Vec<String>,
    pub files: AtomicU64,
    pub folders: AtomicU64,
    pub bytes: AtomicU64,
    pub files_read: AtomicU64,
    pub bytes_read: AtomicU64,
    pub bytes_uploaded: AtomicU64,
    skipped: AtomicU64,
    warned: AtomicBool,
    current: Mutex<Option<String>>,
    warnings: Mutex<Vec<Warning>>,
    expected: Mutex<Option<Counted>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the admin is told: the English text, and the code the web interface has a sentence for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub message: String,
    pub reason: Reason,
}

impl Said {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            reason: Reason {
                code: code.to_owned(),
                detail: None,
            },
        }
    }

    /// `detail` is what the sentence of the code is about.
    pub fn about(code: &str, detail: impl Into<String>, message: impl Into<String>) -> Self {
        let mut said = Self::new(code, message);
        said.reason.detail = Some(detail.into());
        said
    }

    pub fn warning(self, path: &str) -> Warning {
        Warning {
            path: path.to_owned(),
            message: self.message,
            reason: Some(self.reason),
        }
    }

    /// The answer to a command that could not be done.
    pub fn failed(self) -> CommandResult {
        CommandResult::Failed {
            message: self.message,
            reason: Some(self.reason),
            warnings: Vec::new(),
        }
    }
}

impl Shared {
    pub fn of(paths: &[String]) -> Self {
        Self {
            tops: paths.to_vec(),
            ..Self::default()
        }
    }

    /// `skipped` when the warning means something is missing from the backup, not only that it
    /// is not as it should be. Past [`MAX_WARNINGS`] only the count remains, except for one that
    /// says a whole path of the job is left out: it takes the place of the last that does not.
    pub fn warn(&self, path: &str, said: Said, skipped: bool) {
        let is_top = |path: &str| self.tops.iter().any(|top| top == path);
        self.warned.store(true, Relaxed);
        if skipped {
            self.skipped.fetch_add(1, Relaxed);
        }
        let mut warnings = lock(&self.warnings);
        if warnings.len() < MAX_WARNINGS {
            warnings.push(said.warning(path));
        } else if lacks_path(&said.reason.code) || (skipped && is_top(path)) {
            let other = |warning: &Warning| {
                let reason = warning.reason.as_ref();
                !is_top(&warning.path) && !reason.is_some_and(|reason| lacks_path(&reason.code))
            };
            if let Some(at) = warnings.iter().rposition(other) {
                warnings.remove(at);
                warnings.push(said.warning(path));
            }
        }
    }

    pub fn warned(&self) -> bool {
        self.warned.load(Relaxed)
    }

    pub fn warnings(&self) -> Vec<Warning> {
        lock(&self.warnings).clone()
    }

    pub fn set_current(&self, path: &str) {
        *lock(&self.current) = Some(path.to_owned());
    }

    pub fn current(&self) -> Option<String> {
        lock(&self.current).clone()
    }

    /// What the run will go through, as counted ahead.
    pub fn expect(&self, counted: Counted) {
        *lock(&self.expected) = Some(counted);
    }

    pub fn expected(&self) -> Option<Counted> {
        *lock(&self.expected)
    }

    pub fn stats(&self) -> RunStats {
        RunStats {
            files: self.files.load(Relaxed),
            folders: self.folders.load(Relaxed),
            bytes: self.bytes.load(Relaxed),
            files_read: self.files_read.load(Relaxed),
            bytes_read: self.bytes_read.load(Relaxed),
            bytes_uploaded: self.bytes_uploaded.load(Relaxed),
            files_skipped: self.skipped.load(Relaxed),
        }
    }

    pub fn add(counter: &AtomicU64, amount: u64) {
        counter.fetch_add(amount, Relaxed);
    }

    /// Takes back what was counted for a read that is made again.
    pub fn take_back(counter: &AtomicU64, amount: u64) {
        let mut now = counter.load(Relaxed);
        while let Err(seen) =
            counter.compare_exchange_weak(now, now.saturating_sub(amount), Relaxed, Relaxed)
        {
            now = seen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server protects the last backup of a path by these; a full list must not swallow them.
    #[test]
    fn a_path_left_out_is_named_however_full_the_list_is() {
        let shared = Shared::default();
        for n in 0..MAX_WARNINGS {
            let said = Said::new(reason::FILE_GONE, "gone");
            shared.warn(&format!("/early/{n}"), said, true);
        }
        let codes = reason::WITHOUT_A_PATH;
        for code in codes {
            shared.warn(&format!("/later/{code}"), Said::new(code, "left out"), true);
        }
        let kept = shared.warnings();
        assert_eq!(kept.len(), MAX_WARNINGS, "no more than the server takes");
        assert_eq!(kept[0].path, "/early/0");
        for code in codes {
            let path = format!("/later/{code}");
            assert!(kept.iter().any(|warning| warning.path == path), "{code}");
        }
    }

    /// Any gap at the path itself says so too, whatever its reason.
    #[test]
    fn a_gap_at_a_path_of_the_job_is_named_however_full_the_list_is() {
        let shared = Shared::of(&["/early".into(), "/later".into()]);
        for n in 0..MAX_WARNINGS {
            let said = Said::new(reason::FILE_GONE, "gone");
            shared.warn(&format!("/early/{n}"), said, true);
        }
        let said = |code| Said::new(code, "left out");
        shared.warn("/later", said(reason::FOLDER_CHANGED), true);
        shared.warn("/later/deep", said(reason::FOLDER_CHANGED), true);
        shared.warn("/early", said(reason::FILE_UNREADABLE), true);
        let kept = shared.warnings();
        assert_eq!(kept.len(), MAX_WARNINGS);
        let has = |path: &str| kept.iter().any(|warning| warning.path == path);
        assert!(has("/later") && has("/early") && !has("/later/deep"));
        assert_eq!(shared.stats().files_skipped, MAX_WARNINGS as u64 + 3);
    }

    #[test]
    fn warnings_are_capped_but_counted() {
        let shared = Shared::default();
        assert!(!shared.warned());
        for _ in 0..MAX_WARNINGS + 5 {
            shared.warn("/a", Said::new("x", "x"), true);
        }
        shared.warn("/b", Said::new("x", "changed"), false);
        assert!(shared.warned());
        assert_eq!(shared.warnings().len(), MAX_WARNINGS);
        assert_eq!(shared.stats().files_skipped, MAX_WARNINGS as u64 + 5);
    }
}
