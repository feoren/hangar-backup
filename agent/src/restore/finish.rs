//! Small new files get their content, reach the disk and get their name on a few threads at once:
//! each of these steps waits for the disk, which takes many such waits together. One file after
//! the other, a restore of many small files would be as slow as the disk answers one of them.
//!
//! Nothing here counts or warns: the restore collects what became of each file, in the order of the
//! list, and does that before it leaves the folder.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Write as _};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use bytes::Bytes;
use hangar_backup_protocol::{Entry, EntryKind, MIN_CHUNK_BYTES};

use super::TEMPORARY;
use crate::control::{Control, Halt};
use crate::place::{self, Handover, Lacking, Placer};

/// Files on the way at most, each with a thread of its own. They hold their content, so this also
/// bounds the memory.
const AT_ONCE: usize = 16;

/// Whether a file may be written beside others. A larger one takes long enough on its own, and a
/// name that a system may take for another one must be there before the next is looked at.
pub(super) fn takes(entry: &Entry, name: &str) -> bool {
    let small = matches!(&entry.kind,
        EntryKind::File { size, .. } if *size <= u64::from(MIN_CHUNK_BYTES));
    // Other letters have more than one way to be the same, and `~` marks short names on Windows.
    small && name.is_ascii() && !name.contains('~') && !name.ends_with(['.', ' '])
}

fn temporary(number: usize) -> String {
    format!("{TEMPORARY}.{number}")
}

/// The names the files on the way are written under.
pub(super) fn temporaries() -> impl Iterator<Item = String> {
    (0..AT_ONCE).map(temporary)
}

pub(super) fn is_temporary(name: &str) -> bool {
    temporaries().any(|own| own.eq_ignore_ascii_case(name))
}

/// One file, created and still empty.
pub(super) struct Job {
    pub file: File,
    pub content: Bytes,
    pub entry: Entry,
    pub handover: Handover,
    pub placer: Placer,
    pub control: Arc<Control>,
    /// Whether the admin chose to take the place of what has the name.
    pub overwrite: bool,
}

pub(super) struct Done {
    pub size: u64,
    pub what: Outcome,
}

pub(super) enum Outcome {
    Placed {
        lacking: Lacking,
        /// Whether what is set after the file has its name could be set.
        attributes: bool,
    },
    /// Something has its name by now, or, when overwriting, it could not get it without taking the
    /// place of anything. What was written stays for the restore to decide about.
    Appeared {
        file: File,
        lacking: Lacking,
        entry: Box<Entry>,
    },
    /// What was written is removed.
    Failed(io::Error),
    /// The same: the order was withdrawn or the agent stops before the file got its name.
    Halted(Halt),
    /// The thread ended in the middle: what it wrote may still be there.
    Lost,
}

/// A file on the way.
pub(super) struct Pending {
    pub path: String,
    pub name: String,
    pub temporary: String,
    pub outcome: Done,
}

struct Waiting {
    path: String,
    name: String,
    temporary: String,
    size: u64,
    done: Receiver<Done>,
}

type Task = (Job, Sender<Done>);

/// The threads, which begin with the first file and end when this is dropped.
#[derive(Default)]
pub(super) struct Finishers {
    tasks: Option<Sender<Task>>,
    /// In the order of the list.
    waiting: VecDeque<Waiting>,
    submitted: usize,
    threads: Vec<JoinHandle<()>>,
}

impl Drop for Finishers {
    /// Waits for the threads, which write into a folder that must stay held as long as they do.
    /// Each of their waits for another program ends by itself.
    fn drop(&mut self) {
        self.tasks = None;
        for thread in self.threads.drain(..) {
            // One that panicked has ended as well.
            let _ = thread.join();
        }
    }
}

impl Finishers {
    pub fn is_idle(&self) -> bool {
        self.waiting.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.waiting.len() >= AT_ONCE
    }

    /// Whether a file on the way may have this name. The names here are ASCII, see [`takes`].
    pub fn holds(&self, name: &str) -> bool {
        let mut waiting = self.waiting.iter();
        waiting.any(|file| file.name.eq_ignore_ascii_case(name))
    }

    /// The name for the next file. Free as long as this is not full: they are collected in order.
    pub fn temporary(&self) -> String {
        temporary(self.submitted % AT_ONCE)
    }

    /// Starts the threads if they are not there. `false` when the system starts none: then the
    /// files are written one after the other.
    pub fn ready(&mut self) -> bool {
        if self.tasks.is_none() {
            if let Some((tasks, threads)) = start() {
                self.tasks = Some(tasks);
                self.threads.extend(threads);
            }
        }
        self.tasks.is_some()
    }

    /// Only after [`Finishers::ready`].
    pub fn submit(&mut self, job: Job, temporary: String, name: String) -> io::Result<()> {
        let gone = || io::Error::other("the threads that write have ended");
        let tasks = self.tasks.as_ref().ok_or_else(gone)?;
        let (sender, done) = mpsc::channel();
        let (path, size) = (job.entry.path.clone(), job.content.len() as u64);
        if tasks.send((job, sender)).is_err() {
            // The next file starts new ones.
            self.tasks = None;
            return Err(gone());
        }
        self.waiting.push_back(Waiting {
            path,
            name,
            temporary,
            size,
            done,
        });
        self.submitted += 1;
        Ok(())
    }

    /// Waits for the oldest file on the way.
    pub fn next(&mut self) -> Option<Pending> {
        let file = self.waiting.pop_front()?;
        let outcome = file.done.recv().unwrap_or_else(|_| Done {
            size: file.size,
            what: Outcome::Lost,
        });
        Some(Pending {
            path: file.path,
            name: file.name,
            temporary: file.temporary,
            outcome,
        })
    }
}

/// As many threads as the system starts, up to [`AT_ONCE`]; `None` when that is none.
fn start() -> Option<(Sender<Task>, Vec<JoinHandle<()>>)> {
    let (tasks, queue) = mpsc::channel::<Task>();
    let queue = Arc::new(Mutex::new(queue));
    let started: Vec<_> = (0..AT_ONCE)
        .map_while(|_| spawn(queue.clone()).ok())
        .collect();
    (!started.is_empty()).then_some((tasks, started))
}

fn spawn(queue: Arc<Mutex<Receiver<Task>>>) -> io::Result<JoinHandle<()>> {
    #[cfg(feature = "test-hooks")]
    if !crate::testing::takes_thread() {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    std::thread::Builder::new()
        .name("restore-finish".into())
        .spawn(move || loop {
            // The lock is only held while waiting for the next file.
            let next = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
            let Ok((job, answer)) = next else {
                return;
            };
            let size = job.content.len() as u64;
            let what = finish(job);
            // Nobody waits any more when the restore is gone.
            let _ = answer.send(Done { size, what });
        })
}

/// The same steps in the same order as for any other file: content, times and rights, on the disk,
/// name, and what can only be set then.
fn finish(job: Job) -> Outcome {
    let Job {
        mut file,
        content,
        entry,
        handover,
        placer,
        control,
        overwrite,
    } = job;
    let written = file
        .write_all(&content)
        .and_then(|()| place::finish_file(&file, &entry, handover))
        .and_then(|lacking| file.sync_all().map(|()| lacking));
    let failed = |file: File, error| {
        drop(file);
        placer.discard();
        Outcome::Failed(error)
    };
    let lacking = match written {
        Ok(lacking) => lacking,
        Err(error) => return failed(file, error),
    };
    if let Some(reason) = control.halted() {
        drop(file);
        placer.discard();
        return Outcome::Halted(reason);
    }
    match placer.place() {
        Ok(()) => Outcome::Placed {
            lacking,
            attributes: place::finish_placed(&file, &entry).is_ok(),
        },
        // Not every file system can place without replacing, and it need not when the admin chose to
        // replace. A lasting error comes back from the replacing.
        Err(error) if overwrite || error.kind() == io::ErrorKind::AlreadyExists => {
            Outcome::Appeared {
                file,
                lacking,
                entry: Box::new(entry),
            }
        }
        Err(error) => failed(file, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::{resolve, Budget};
    use crate::testutil::TempDir;

    /// What holds the folder is dropped after the threads, so dropping them has to wait.
    #[test]
    fn dropping_waits_for_every_file_on_the_way() {
        let temp = TempDir::new("finish-drop");
        let folder = crate::paths::to_protocol(temp.path()).unwrap();
        let dir = resolve(&folder, false, &Budget::default()).unwrap().dir;
        let mut finishers = Finishers::default();
        assert!(finishers.ready());
        for number in 0..AT_ONCE {
            let (name, temporary) = (format!("file{number}"), finishers.temporary());
            let entry = Entry {
                path: format!("{folder}/{name}"),
                kind: EntryKind::File {
                    size: u64::from(MIN_CHUNK_BYTES),
                    chunks: Vec::new(),
                },
                modified_ns: 1_500_000_000_000_000_000,
                changed_ns: None,
                mode: None,
                uid: None,
                gid: None,
                readonly: false,
                hidden: false,
                system: false,
            };
            let job = Job {
                file: dir.create(&temporary).unwrap(),
                content: Bytes::from(vec![7; MIN_CHUNK_BYTES as usize]),
                entry,
                handover: Handover {
                    owner: false,
                    special: false,
                },
                placer: dir.placer(&temporary, &name).unwrap(),
                control: Control::idle(),
                overwrite: false,
            };
            finishers.submit(job, temporary, name).unwrap();
        }
        drop(finishers);
        for number in 0..AT_ONCE {
            assert!(
                temp.path().join(format!("file{number}")).exists(),
                "{number}"
            );
        }
    }
}
