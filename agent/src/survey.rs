//! Looks at what lies in folders without reading a file: what a backup of them would take, and every
//! file and link in one place for the server to compare. Both go through [`Walker`], so what counts
//! is what a backup counts, but for the patterns.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hangar_backup_protocol::agent::{Counted, CoverEntry, CoverFound};
use hangar_backup_protocol::measure::{
    GroupSize, MeasureAnswer, MeasureRequest, MAX_MEASURE_GROUPS, MAX_UNCOVERED,
};
use hangar_backup_protocol::pattern::{split_path, Excludes, Name};
use hangar_backup_protocol::{is_below, reason, ChunkId, Entry, EntryKind};

use crate::device::platform;
use crate::earlier::Earlier;
use crate::place::Private;
use crate::shared::Shared;
use crate::walk::{plan_roots, Sink, Stopped, Walker};

/// A page for the server goes out once its paths and targets are this large, far below what a
/// request may be also with every character written out in JSON.
const PAGE_BYTES: usize = 32 * 1024;
const PAGE_ENTRIES: usize = 500;

/// Walks `paths` by the rules of a backup. `false` when `halted` ended it early.
fn walk<S: Sink>(
    sink: &mut S,
    paths: &[String],
    excludes: &Excludes,
    private: &Private,
    halted: &dyn Fn() -> bool,
) -> bool {
    let shared = Shared::of(paths);
    Walker::new(
        sink,
        &shared,
        excludes,
        Earlier::default(),
        0,
        Duration::ZERO,
        halted,
    )
    .looking_only()
    .keeping_out(private)
    .run(paths)
    .is_ok()
}

/// Whether something could not be looked at. A link is backed up as itself and an empty folder has
/// nothing to lose.
fn is_unreadable(code: &str) -> bool {
    !matches!(code, reason::PATH_IS_LINK | reason::PATH_EMPTY)
}

struct Measuring {
    /// The paths of the job and how many names each has.
    roots: Vec<(String, usize)>,
    /// The patterns of each group, in the order of the answer.
    groups: Vec<Excludes>,
    /// Shared, so that whoever stops waiting for a dead drive still has the numbers until then.
    answer: Arc<Mutex<MeasureAnswer>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sink for Measuring {
    fn entry(&mut self, entry: Entry) -> Result<(), Stopped> {
        let bytes = match entry.kind {
            EntryKind::File { size, .. } => size,
            EntryKind::Symlink { .. } => 0,
            EntryKind::Directory => return Ok(()),
        };
        let root = self
            .roots
            .iter()
            .find(|(root, _)| entry.path == *root || is_below(&entry.path, root));
        let from = root.map_or(1, |(_, names)| *names);
        let names: Vec<Name> = split_path(&entry.path, platform());
        let mut answer = lock(&self.answer);
        answer.files += 1;
        answer.bytes = answer.bytes.saturating_add(bytes);
        // A group takes a file also by a folder above it, as the walk would not have entered it.
        for (index, group) in self.groups.iter().enumerate() {
            if group.match_from(&names, from) {
                answer.groups[index].files += 1;
                answer.groups[index].bytes = answer.groups[index].bytes.saturating_add(bytes);
            }
        }
        Ok(())
    }

    fn chunk(&mut self, _: ChunkId, _: Vec<u8>) -> Result<(), Stopped> {
        Ok(())
    }

    fn left_out(&mut self, _: &str, code: &str) {
        // The request's own patterns are meant to leave things out.
        if is_unreadable(code) && code != reason::PATH_EXCLUDED {
            lock(&self.answer).unreadable += 1;
        }
    }
}

/// The answer before anything was counted. `partial` until a walk went to its end.
pub fn nothing_measured(request: &MeasureRequest) -> MeasureAnswer {
    MeasureAnswer {
        files: 0,
        bytes: 0,
        unreadable: 0,
        partial: true,
        groups: request
            .groups
            .iter()
            .take(MAX_MEASURE_GROUPS)
            .map(|group| GroupSize {
                id: group.id.clone(),
                files: 0,
                bytes: 0,
            })
            .collect(),
        bytes_per_second: None,
    }
}

/// Counts into `answer`, which starts as [`nothing_measured`].
pub fn measure(
    request: &MeasureRequest,
    private: &Private,
    answer: &Arc<Mutex<MeasureAnswer>>,
    halted: &dyn Fn() -> bool,
) {
    let groups = request
        .groups
        .iter()
        .take(MAX_MEASURE_GROUPS)
        .map(|group| Excludes::new(&group.patterns, platform()))
        .collect();
    let roots = plan_roots(&request.paths)
        .into_iter()
        .map(|root| {
            let names = split_path(&root, platform()).len();
            (root, names)
        })
        .collect();
    let mut measuring = Measuring {
        roots,
        groups,
        answer: answer.clone(),
    };
    let excludes = Excludes::new(&request.excludes, platform());
    let whole = walk(&mut measuring, &request.paths, &excludes, private, halted);
    lock(answer).partial = !whole;
}

struct Listing<'a> {
    send: &'a mut dyn FnMut(Vec<CoverEntry>) -> Result<(), Stopped>,
    page: Vec<CoverEntry>,
    page_bytes: usize,
    unreadable: u64,
    /// The receiving end is gone.
    stopped: bool,
}

impl Listing<'_> {
    fn add(&mut self, entry: CoverEntry) {
        let target = match &entry.found {
            CoverFound::Symlink { target } => target.len(),
            CoverFound::File { .. } | CoverFound::Unreadable => 0,
        };
        self.page_bytes += entry.path.len() + target;
        self.page.push(entry);
        if self.page_bytes >= PAGE_BYTES || self.page.len() >= PAGE_ENTRIES {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let page = std::mem::take(&mut self.page);
        self.page_bytes = 0;
        if !page.is_empty() && !self.stopped {
            self.stopped = (self.send)(page).is_err();
        }
    }
}

impl Sink for Listing<'_> {
    fn entry(&mut self, entry: Entry) -> Result<(), Stopped> {
        let found = match entry.kind {
            EntryKind::File { size, .. } => CoverFound::File {
                size,
                modified_ns: entry.modified_ns,
            },
            EntryKind::Symlink { target, .. } => CoverFound::Symlink { target },
            EntryKind::Directory => return Ok(()),
        };
        self.add(CoverEntry {
            path: entry.path,
            found,
        });
        match self.stopped {
            true => Err(Stopped),
            false => Ok(()),
        }
    }

    fn chunk(&mut self, _: ChunkId, _: Vec<u8>) -> Result<(), Stopped> {
        Ok(())
    }

    fn left_out(&mut self, path: &str, code: &str) {
        if !is_unreadable(code) {
            return;
        }
        self.unreadable += 1;
        // The server names no more than these.
        if self.unreadable <= MAX_UNCOVERED as u64 {
            self.add(CoverEntry {
                path: path.to_owned(),
                found: CoverFound::Unreadable,
            });
        }
    }
}

/// How a listing ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    pub unreadable: u64,
    pub partial: bool,
}

/// Hands every file and link at `path` to `send`, page by page. Nothing is excluded.
pub fn list(
    path: &str,
    private: &Private,
    send: &mut dyn FnMut(Vec<CoverEntry>) -> Result<(), Stopped>,
    halted: &dyn Fn() -> bool,
) -> Listed {
    let mut listing = Listing {
        send,
        page: Vec::new(),
        page_bytes: 0,
        unreadable: 0,
        stopped: false,
    };
    let excludes = Excludes::new(&[], platform());
    let whole = walk(&mut listing, &[path.to_owned()], &excludes, private, halted);
    listing.flush();
    Listed {
        unreadable: listing.unreadable,
        partial: !whole || listing.stopped,
    }
}

/// Counts what a first backup will go through, beside the backup itself.
pub struct Ahead(Arc<AtomicBool>);

impl Ahead {
    /// `private`: the agent's folders. Only a count that went to the end is noted in `shared`: a
    /// part of one would let the progress jump.
    pub fn count(
        shared: Arc<Shared>,
        paths: Vec<String>,
        excludes: Vec<String>,
        folders: Vec<PathBuf>,
    ) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let stop = over.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(private) = Private::new(&folders) else {
                return;
            };
            let request = MeasureRequest {
                paths,
                excludes,
                groups: Vec::new(),
            };
            let answer = Arc::new(Mutex::new(nothing_measured(&request)));
            measure(&request, &private, &answer, &|| stop.load(Relaxed));
            let answer = lock(&answer);
            if !answer.partial {
                shared.expect(Counted {
                    files: answer.files,
                    bytes: answer.bytes,
                });
            }
        });
        Self(over)
    }
}

/// The run is over, however it ended.
impl Drop for Ahead {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests;
