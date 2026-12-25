//! Walks the paths of a job in the order of `compare_paths` and hands every entry and every new
//! chunk to a [`Sink`]. Links are stored, never followed; pipes, sockets and devices are left
//! out; whatever cannot be read becomes a warning.
//!
//! A file that is gone after its folder was listed may have been deleted, or the drive may have
//! gone: only a folder that is still the same one (on Unix by device and inode) vouches for the
//! first. Everything else makes the path of the job incomplete, which the run says out loud.
//!
//! What earlier runs have listed only saves reading: a file comes from there when it is on the disk
//! now and unchanged, never because it was there once.

use crate::shared::Said;
use hangar_backup_protocol::pattern::Excludes;
use hangar_backup_protocol::reason;
use std::collections::HashSet;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hangar_backup_protocol::{compare_paths, is_below, validate_path, ChunkId, Entry, EntryKind};

use crate::changed;
#[cfg(test)]
use crate::device::platform;
use crate::earlier::Earlier;
use crate::numbers::Numbers;
use crate::paths;
use crate::place::{own_file, own_folder, Private};
use crate::read::{self, describe, Attrs, Failure, FileId, Outcome};
use crate::restore::is_own_name;
use crate::shadow::Shadow;
use crate::shared::Shared;
use crate::within::Within;

/// The run is over (cancelled, or the receiving end is gone); not an error of the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

pub trait Sink {
    fn entry(&mut self, entry: Entry) -> Result<(), Stopped>;
    /// A chunk the walk has not handed over before in this run, sent before the entry that names
    /// it.
    fn chunk(&mut self, id: ChunkId, data: Vec<u8>) -> Result<(), Stopped>;
    /// Something that is there is not handed over, with the code of why. A backup says so in its
    /// warnings and needs nothing from this.
    fn left_out(&mut self, _path: &str, _code: &str) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub roots: usize,
    /// Paths of the job that were read completely enough to count: not a link, not empty, not
    /// excluded, not lost on the way.
    pub readable: usize,
    /// Folders that hold nothing at all.
    pub empty: usize,
}

/// Virtual file systems that hold no data of the device; skipped unless the job names them.
const LINUX_VIRTUAL: [&str; 4] = ["/proc", "/sys", "/dev", "/run"];

/// Sorted, without duplicates and without paths inside another one. Windows does not tell
/// `c:/Users` from `C:/users`.
pub fn plan_roots(paths: &[String]) -> Vec<String> {
    plan_roots_with(paths, cfg!(windows))
}

pub fn plan_roots_with(paths: &[String], ignore_case: bool) -> Vec<String> {
    let mut items: Vec<(String, String)> = paths
        .iter()
        .map(|path| {
            let mut path = path.clone();
            let drive = path.as_bytes().get(1) == Some(&b':');
            if ignore_case && drive {
                path[..1].make_ascii_uppercase();
            }
            let key = if ignore_case {
                path.to_lowercase()
            } else {
                path.clone()
            };
            (key, path)
        })
        .collect();
    items.sort_by(|a, b| compare_paths(&a.0, &b.0));
    items.dedup_by(|a, b| a.0 == b.0);
    let mut kept: Vec<(String, String)> = Vec::new();
    for item in items {
        if !kept.iter().any(|root| is_below(&item.0, &root.0)) {
            kept.push(item);
        }
    }
    let mut kept: Vec<String> = kept.into_iter().map(|(_, path)| path).collect();
    // The key only finds what is the same; the file list has the order of the real names.
    kept.sort_by(|a, b| compare_paths(a, b));
    kept
}

struct Frame {
    path: String,
    system: PathBuf,
    id: Option<FileId>,
    names: std::vec::IntoIter<String>,
    /// One of the agent's folders, in which its own names are left out.
    own: bool,
    /// Who owns the folder and its mode, for files with a second name.
    #[cfg(unix)]
    owner: (u32, u32),
}

#[cfg(unix)]
fn owner_and_mode(meta: &Metadata) -> (u32, u32) {
    use std::os::unix::fs::MetadataExt as _;
    (meta.uid(), meta.mode())
}

/// What a visit found.
enum Seen {
    Read,
    /// Could not be read; the warning is given.
    Failed,
    Link,
    Special,
    Empty,
}

pub struct Walker<'a, S: Sink> {
    sink: &'a mut S,
    shared: &'a Shared,
    excludes: &'a Excludes,
    earlier: Earlier,
    seed: u64,
    settle: Duration,
    halted: &'a dyn Fn() -> bool,
    named: HashSet<String>,
    seen: HashSet<ChunkId>,
    stack: Vec<Frame>,
    /// The current path of the job.
    within: Option<Within>,
    /// Something of the current path of the job went missing in a way no deletion explains.
    lost: bool,
    /// See [`Summary::empty`].
    empty: usize,
    /// Where files that other programs hold open are read from.
    shadow: Shadow,
    /// What is left out without a word.
    private: Option<&'a Private>,
    /// No file is opened: its entry has the size the folder says, and no chunks.
    look_only: bool,
}

impl<'a, S: Sink> Walker<'a, S> {
    pub fn new(
        sink: &'a mut S,
        shared: &'a Shared,
        excludes: &'a Excludes,
        earlier: Earlier,
        seed: u64,
        settle: Duration,
        halted: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            sink,
            shared,
            excludes,
            earlier,
            seed,
            settle,
            halted,
            named: HashSet::new(),
            seen: HashSet::new(),
            stack: Vec::new(),
            within: None,
            lost: false,
            empty: 0,
            shadow: Shadow::new(&[]),
            private: None,
            look_only: false,
        }
    }

    /// Walks by the same rules and reads nothing but folders and metadata.
    pub fn looking_only(mut self) -> Self {
        self.look_only = true;
        self
    }

    /// Leaves out the agent's own folders and files.
    pub fn keeping_out(mut self, private: &'a Private) -> Self {
        self.private = Some(private);
        self
    }

    /// Whether the folder or file at `system` is one of the agent's own, or below them.
    fn is_private(&self, system: &Path, meta: &Metadata) -> bool {
        let Some(private) = self.private.filter(|private| !private.is_empty()) else {
            return false;
        };
        if meta.is_dir() {
            private.is_folder_inside(self.identity(system, meta))
        } else {
            meta.is_file()
                && private.may_be_file(meta.len())
                && private.is_file(self.identity(system, meta))
        }
    }

    fn is_private_top(&self, system: &Path, meta: &Metadata) -> bool {
        self.private
            .is_some_and(|private| private.is_top(self.identity(system, meta)))
    }

    /// Which folder or file this is. Windows says so only of one that is open, for which its
    /// attributes are enough, also while another program holds it.
    fn identity(&self, system: &Path, meta: &Metadata) -> Option<(u64, u64)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let _ = system;
            Some((meta.dev(), meta.ino()))
        }
        #[cfg(windows)]
        {
            let _ = meta;
            let (file, _) = self.within().ok()?.real(system).ok()?;
            crate::place::id_of(&file)
        }
    }

    pub fn run(mut self, job_paths: &[String]) -> Result<Summary, Stopped> {
        self.named = job_paths.iter().cloned().collect();
        let roots = plan_roots(job_paths);
        self.shadow = Shadow::new(&roots);
        let mut readable = 0;
        for root in &roots {
            if self.root(root)? {
                readable += 1;
            }
        }
        Ok(Summary {
            roots: roots.len(),
            readable,
            empty: self.empty,
        })
    }

    /// Always there while a path of the job is walked.
    fn within(&self) -> Result<&Within, Failure> {
        self.within.as_ref().ok_or(Failure::Gone)
    }

    /// Whether a folder is still there and still the one with this identity.
    fn intact(&self, system: &Path, id: Option<FileId>) -> bool {
        self.within()
            .and_then(|within| within.look(system))
            .is_ok_and(|meta| {
                meta.is_dir()
                    && id.is_none_or(|id| {
                        read::file_id(&meta, self.numbers(system, &meta)) == Some(id)
                    })
            })
    }

    /// What the file system of `meta` promises about its numbers, asked once per device.
    fn numbers(&self, system: &Path, meta: &Metadata) -> Numbers {
        self.within
            .as_ref()
            .map_or(Numbers::Lasting, |within| within.numbers_at(system, meta))
    }

    fn warn(&mut self, path: &str, said: Said) {
        self.sink.left_out(path, &said.reason.code);
        self.shared.warn(path, said, true);
    }

    fn root(&mut self, path: &str) -> Result<bool, Stopped> {
        self.lost = false;
        if self.excludes.matches(paths::file_name(path), path) {
            self.warn(
                path,
                Said::new(
                    reason::PATH_EXCLUDED,
                    "Excluded by the job's own patterns; nothing is backed up.",
                ),
            );
            return Ok(false);
        }
        let system = paths::to_system(path);
        let looked = Within::new(&system).and_then(|within| {
            let meta = within.look(&system)?;
            Ok((within, meta))
        });
        let meta = match looked {
            Ok((within, meta)) => {
                self.within = Some(within);
                meta
            }
            Err(Failure::Gone) => {
                self.warn(path, missing());
                return Ok(false);
            }
            Err(failure) => {
                self.warn(path, failure.said());
                return Ok(false);
            }
        };
        if self.is_private(&system, &meta) {
            self.warn(
                path,
                Said::new(
                    reason::PATH_EXCLUDED,
                    "Belongs to the Hangar Backup agent; nothing of it is backed up.",
                ),
            );
            return Ok(false);
        }
        if meta.is_dir() && self.is_private_top(&system, &meta) {
            self.warn(
                path,
                Said::new(
                    reason::PATH_EXCLUDED,
                    "Holds the Hangar Backup agent's own files, which are not backed up.",
                ),
            );
        }
        let seen = self.visit(path, &system, &meta)?;
        self.drain()?;
        let reason = match seen {
            Seen::Read => return Ok(!self.lost),
            Seen::Failed => return Ok(false),
            Seen::Link => Said::new(
                reason::PATH_IS_LINK,
                "Is a link; only the link itself is backed up.",
            ),
            Seen::Special => Said::new(
                reason::PATH_EMPTY,
                "Is neither a file nor a folder; nothing is backed up.",
            ),
            Seen::Empty => {
                self.empty += 1;
                Said::new(
                    reason::PATH_EMPTY,
                    "The folder is empty; nothing is backed up.",
                )
            }
        };
        self.warn(path, reason);
        Ok(false)
    }

    /// Visits what the folders on the stack hold, deepest and first name first.
    fn drain(&mut self) -> Result<(), Stopped> {
        while let Some(frame) = self.stack.last_mut() {
            if (self.halted)() {
                return Err(Stopped);
            }
            let Some(name) = frame.names.next() else {
                if let Some(frame) = self.stack.pop() {
                    self.close(&frame);
                }
                continue;
            };
            let path = paths::join(&frame.path, &name);
            let system = frame.system.join(&name);
            self.child(&path, &system, &name)?;
        }
        Ok(())
    }

    /// A folder is only finished when it is still the one that was listed: an unmounted drive
    /// leaves an empty folder of the same name behind.
    fn close(&mut self, frame: &Frame) {
        if !self.intact(&frame.system, frame.id) {
            self.warn(
                &frame.path,
                Said::new(reason::FOLDER_CHANGED, "The folder changed or went away while it was read; it may have been unmounted."),
            );
            // Somebody may well delete a folder meanwhile. Only without the path of the job itself
            // is this no backup of it any more.
            let root = self.stack.first().unwrap_or(frame);
            self.lost |= !self.intact(&root.system, root.id);
        }
    }

    fn child(&mut self, path: &str, system: &Path, name: &str) -> Result<(), Stopped> {
        if validate_path(path).is_err() {
            self.warn(
                path,
                Said::new(reason::NAME_UNUSABLE, "The name cannot be backed up."),
            );
            return Ok(());
        }
        if self.excludes.matches(name, path) || self.virtual_folder(path) {
            return Ok(());
        }
        // By the folder and the name, so that also what was made since the run began is left out.
        let own = self.stack.last().is_some_and(|frame| frame.own);
        match self.within().and_then(|within| within.look(system)) {
            // The files of Windows' memory can never be backed up, which is no loss, so they are
            // passed over like an excluded path: a run over a whole drive must not end with warnings
            // for them. Only files: a folder of such a name could hide anything.
            Ok(meta) if meta.is_file() && keeps_to_itself(path) => Ok(()),
            Ok(meta) if is_own_name(name) => {
                // What an unfinished restore left behind is nobody's file. It never makes folders
                // of this name, and whoever does must not hide anything in one.
                if meta.is_dir() {
                    self.warn(
                        path,
                        Said::new(
                            reason::NAME_RESERVED,
                            "The name is kept for restores; nothing is backed up.",
                        ),
                    );
                }
                if !meta.is_dir() {
                    self.sink.left_out(path, reason::NAME_RESERVED);
                }
                Ok(())
            }
            Ok(meta)
                if (own && meta.is_dir() && own_folder(name))
                    || (own && !meta.is_dir() && own_file(name))
                    || self.is_private(system, &meta) =>
            {
                self.sink.left_out(path, reason::OWN_FOLDER);
                Ok(())
            }
            Ok(meta) => self.visit(path, system, &meta).map(drop),
            Err(Failure::Gone) => {
                self.gone(path);
                Ok(())
            }
            Err(failure) => {
                self.warn(path, failure.said());
                Ok(())
            }
        }
    }

    /// Not there although its folder listed it: deleted since, if the folder is still the one
    /// that was listed. Otherwise nothing else in it can be trusted to be there.
    fn gone(&mut self, path: &str) {
        match self.stack.last() {
            Some(folder) if self.intact(&folder.system, folder.id) => {}
            Some(_) => {
                if let Some(frame) = self.stack.pop() {
                    self.close(&frame);
                }
            }
            // The path of the job itself.
            None => {
                self.warn(path, missing());
                self.lost = true;
            }
        }
    }

    fn virtual_folder(&self, path: &str) -> bool {
        cfg!(target_os = "linux") && LINUX_VIRTUAL.contains(&path) && !self.named.contains(path)
    }

    fn visit(&mut self, path: &str, system: &Path, meta: &Metadata) -> Result<Seen, Stopped> {
        let kind = meta.file_type();
        if kind.is_symlink() {
            self.link(path, system, meta)
        } else if kind.is_dir() {
            self.folder(path, system, meta)
        } else if kind.is_file() {
            self.file(path, system, meta)
        } else {
            Ok(Seen::Special)
        }
    }

    fn entry(
        &mut self,
        path: &str,
        kind: EntryKind,
        modified_ns: i64,
        changed_ns: Option<i64>,
        attrs: Attrs,
    ) -> Result<(), Stopped> {
        self.sink.entry(Entry {
            path: path.to_owned(),
            kind,
            modified_ns,
            changed_ns,
            mode: attrs.mode,
            uid: attrs.uid,
            gid: attrs.gid,
            readonly: attrs.readonly,
            hidden: attrs.hidden,
            system: attrs.system,
        })
    }

    fn link(&mut self, path: &str, system: &Path, meta: &Metadata) -> Result<Seen, Stopped> {
        let target = match self.within().and_then(|within| within.target(system)) {
            Ok(target) => target,
            Err(failure) => {
                self.warn(path, failure.said());
                return Ok(Seen::Failed);
            }
        };
        let Some(target) = target.to_str() else {
            self.warn(
                path,
                Said::new(
                    reason::NAME_UNUSABLE,
                    "The link's target cannot be written as text.",
                ),
            );
            return Ok(Seen::Failed);
        };
        let kind = EntryKind::Symlink {
            target: target.to_owned(),
            folder: read::is_folder_link(meta),
        };
        self.entry(path, kind, read::modified_ns(meta), None, Attrs::of(meta))?;
        Shared::add(&self.shared.files, 1);
        Ok(Seen::Link)
    }

    fn folder(&mut self, path: &str, system: &Path, meta: &Metadata) -> Result<Seen, Stopped> {
        self.entry(
            path,
            EntryKind::Directory,
            read::modified_ns(meta),
            None,
            Attrs::of(meta),
        )?;
        Shared::add(&self.shared.folders, 1);
        let (listed, error) = match self.within().and_then(|within| within.names(system)) {
            Ok(names) => names,
            Err(Failure::Io(error)) => {
                self.warn(path, describe("Folder cannot be listed", &error));
                return Ok(Seen::Failed);
            }
            Err(failure) => {
                self.warn(path, failure.said());
                return Ok(Seen::Failed);
            }
        };
        if let Some(error) = &error {
            self.warn(path, describe("Folder cannot be listed completely", error));
        }
        let mut names = Vec::new();
        for name in &listed {
            match paths::name_text(name) {
                Some(name) => names.push(name.to_owned()),
                None => self.warn(
                    &paths::join(path, &name.to_string_lossy()),
                    Said::new(reason::NAME_UNUSABLE, "The name cannot be written as text."),
                ),
            }
        }
        names.sort_unstable();
        let frame = Frame {
            path: path.to_owned(),
            system: system.to_owned(),
            id: read::file_id(meta, self.numbers(system, meta)),
            names: names.into_iter(),
            own: self.is_private_top(system, meta),
            #[cfg(unix)]
            owner: owner_and_mode(meta),
        };
        if listed.is_empty() && error.is_none() {
            self.close(&frame);
            return Ok(Seen::Empty);
        }
        self.stack.push(frame);
        Ok(Seen::Read)
    }

    fn file(&mut self, path: &str, system: &Path, meta: &Metadata) -> Result<Seen, Stopped> {
        self.file_once_more(path, system, meta, true)
    }

    /// `again`: a file that proves to be another one when it is opened is looked at once more.
    fn file_once_more(
        &mut self,
        path: &str,
        system: &Path,
        meta: &Metadata,
        again: bool,
    ) -> Result<Seen, Stopped> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if read::cloud_only(meta.file_attributes()) {
                self.warn(
                    path,
                    Said::new(reason::FILE_IN_CLOUD, "Only in the cloud, not downloaded."),
                );
                return Ok(Seen::Failed);
            }
        }
        self.shared.set_current(path);
        #[cfg(unix)]
        let folder = {
            use std::os::unix::fs::MetadataExt as _;
            let owner = self.stack.last().map(|frame| frame.owner).or_else(|| {
                let above = system.parent()?;
                std::fs::metadata(above)
                    .ok()
                    .map(|meta| owner_and_mode(&meta))
            });
            // Unknown is nobody's: then no second name of a file that not all may read.
            let (owner, mode) = owner.unwrap_or((u32::MAX, 0));
            // Also for what is taken over from an earlier run without being opened.
            if read::second_name_of_another(meta.nlink(), meta.uid(), meta.mode(), owner, mode) {
                self.warn(path, read::foreign());
                return Ok(Seen::Failed);
            }
            (owner, mode)
        };
        if self.look_only {
            let kind = EntryKind::File {
                size: meta.len(),
                chunks: Vec::new(),
            };
            self.entry(path, kind, read::modified_ns(meta), None, Attrs::of(meta))?;
            Shared::add(&self.shared.files, 1);
            Shared::add(&self.shared.bytes, meta.len());
            return Ok(Seen::Read);
        }
        let within = self.within.as_ref();
        let same = |entry: &Entry| {
            unchanged(entry, system, meta)
                && within.is_some_and(|within| within.keeps_change_time_at(system, meta))
        };
        if let Some(earlier) = self.earlier.find(path, same)? {
            let (modified, changed) = (earlier.modified_ns, earlier.changed_ns);
            self.entry(path, earlier.kind, modified, changed, Attrs::of(meta))?;
            Shared::add(&self.shared.files, 1);
            Shared::add(&self.shared.bytes, meta.len());
            return Ok(Seen::Read);
        }
        let shared = self.shared;
        let (seen, sink) = (&mut self.seen, &mut *self.sink);
        let mut emit = |id: ChunkId, data: Vec<u8>| {
            if seen.insert(id) {
                sink.chunk(id, data)
            } else {
                Ok(())
            }
        };
        let on_read = |bytes| Shared::add(&shared.bytes_read, bytes);
        let Some(within) = &self.within else {
            return Ok(Seen::Failed);
        };
        let expected = read::file_id(meta, within.numbers_at(system, meta));
        #[cfg(unix)]
        let opened_from = &read::OwnNames {
            inner: within,
            folder_owner: folder.0,
            folder_mode: folder.1,
        };
        #[cfg(not(unix))]
        let opened_from = within;
        let mut outcome = read::read_file(
            opened_from,
            system,
            expected,
            self.seed,
            &mut emit,
            &on_read,
            self.halted,
        )?;
        if let Outcome::Locked { counted } = outcome {
            // A lock on a range can be met after chunks were read and counted; the read from the
            // shadow copy counts them again. The shadow copy shows the file as it was at one moment,
            // so nothing can change under that read.
            Shared::take_back(&shared.bytes_read, counted);
            outcome = match self.shadow.opener(within, system, self.halted) {
                Ok(opener) => read::read_file(
                    &*opener,
                    system,
                    expected,
                    self.seed,
                    &mut emit,
                    &on_read,
                    self.halted,
                )?,
                Err(why) => Outcome::Failed(no_shadow(&why)),
            };
        }
        match outcome {
            Outcome::Locked { counted } => {
                Shared::take_back(&shared.bytes_read, counted);
                self.warn(path, read::describe("Cannot be read", &in_use()));
                Ok(Seen::Failed)
            }
            Outcome::Gone => {
                self.gone(path);
                Ok(if self.lost { Seen::Failed } else { Seen::Read })
            }
            Outcome::Swapped if again => self.look_again(path, system),
            Outcome::Swapped => {
                self.warn(path, Failure::Swapped.said());
                Ok(Seen::Failed)
            }
            Outcome::TooManyChunks => {
                self.warn(
                    path,
                    Said::new(
                        reason::FILE_TOO_LARGE,
                        "The file is too large for one backup.",
                    ),
                );
                Ok(Seen::Failed)
            }
            Outcome::Failed(said) => {
                self.warn(path, said);
                Ok(Seen::Failed)
            }
            Outcome::Read(read) => {
                if read.changed {
                    self.shared.warn(
                        path,
                        Said::new(
                            reason::FILE_CHANGED,
                            "Changed while being read; the last version read is kept.",
                        ),
                        false,
                    );
                }
                let kind = EntryKind::File {
                    size: read.size,
                    chunks: read.chunks,
                };
                // Without it the next run reads the file again.
                let changed_ns = read.changed_ns.filter(|time| {
                    !read.changed && changed::settled(*time, read.opened, self.settle)
                });
                self.entry(path, kind, read.modified_ns, changed_ns, read.attrs)?;
                Shared::add(&self.shared.files, 1);
                Shared::add(&self.shared.bytes, read.size);
                Shared::add(&self.shared.files_read, 1);
                Ok(Seen::Read)
            }
        }
    }
}

impl<S: Sink> Walker<'_, S> {
    /// What lies at `path` now, after it was another file than the one the walk saw. A file is read
    /// as it is now, once; whatever it has become instead is visited as that. No second look: a
    /// path that is replaced again and again is a warning, never a loop.
    fn look_again(&mut self, path: &str, system: &Path) -> Result<Seen, Stopped> {
        match self.within().and_then(|within| within.look(system)) {
            Ok(meta) if self.is_private(system, &meta) => Ok(Seen::Read),
            Ok(meta) if meta.is_file() => self.file_once_more(path, system, &meta, false),
            Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {
                self.visit(path, system, &meta)
            }
            Ok(_) => Ok(Seen::Special),
            Err(Failure::Gone) => {
                self.gone(path);
                Ok(if self.lost { Seen::Failed } else { Seen::Read })
            }
            Err(failure) => {
                self.warn(path, failure.said());
                Ok(Seen::Failed)
            }
        }
    }
}

/// The text of the warning for a file that is locked and has no shadow copy to be read from.
/// `reason` comes without a prefix and a full stop.
fn no_shadow(why: &str) -> Said {
    let why = why.trim_end_matches('.');
    let text = format!("Cannot be read: in use by another program, and no shadow copy: {why}.");
    Said::about(reason::FILE_IN_USE, why, text)
}

/// Windows' own files of memory that are always open, and of no use in a backup: the swap files and
/// the hibernation file in the root of a drive.
fn keeps_to_itself(path: &str) -> bool {
    let bytes = path.as_bytes();
    let rooted = bytes.len() > 3 && bytes[1] == b':' && bytes[2] == b'/';
    rooted
        && ["pagefile.sys", "swapfile.sys", "hiberfil.sys"]
            .iter()
            .any(|name| path[3..].eq_ignore_ascii_case(name))
}

/// The error a locked file gives, for the text of its warning.
fn in_use() -> std::io::Error {
    std::io::Error::from_raw_os_error(32)
}

/// Whether the file at `system` is still as `entry` says, as far as size and times tell. The
/// caller has to know that the change time there can be relied on at all.
fn unchanged(entry: &Entry, system: &Path, meta: &Metadata) -> bool {
    let size = match &entry.kind {
        EntryKind::File { size, .. } => *size,
        EntryKind::Directory | EntryKind::Symlink { .. } => return false,
    };
    size == meta.len()
        && entry.modified_ns == read::modified_ns(meta)
        && entry.changed_ns.is_some()
        && entry.changed_ns == changed::of_path(system, meta)
}

/// A path the job names that is not there: it was not lost during the backup.
fn missing() -> Said {
    Said::new(reason::PATH_MISSING, "Cannot be read: not found.")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::testutil::TempDir;

    const SETTLE: Duration = Duration::from_secs(60);

    #[derive(Default)]
    struct Collect {
        entries: Vec<Entry>,
        chunks: Vec<ChunkId>,
    }

    impl Sink for Collect {
        fn entry(&mut self, entry: Entry) -> Result<(), Stopped> {
            self.entries.push(entry);
            Ok(())
        }
        fn chunk(&mut self, id: ChunkId, _: Vec<u8>) -> Result<(), Stopped> {
            self.chunks.push(id);
            Ok(())
        }
    }

    struct Walked {
        sink: Collect,
        shared: Shared,
        summary: Summary,
    }

    fn walk(paths: &[String], excludes: &[&str]) -> Walked {
        let excludes = Excludes::new(
            &excludes.iter().map(|e| (*e).to_owned()).collect::<Vec<_>>(),
            platform(),
        );
        let mut sink = Collect::default();
        let shared = Shared::default();
        let summary = Walker::new(
            &mut sink,
            &shared,
            &excludes,
            Earlier::default(),
            0,
            SETTLE,
            &|| false,
        )
        .run(paths)
        .unwrap();
        Walked {
            sink,
            shared,
            summary,
        }
    }

    fn protocol(path: &Path) -> String {
        paths::to_protocol(path).unwrap()
    }

    /// Walks again with what an earlier walk listed, as if all of it had settled.
    fn walk_after(root: &str, mut listed: Vec<Entry>) -> Walked {
        for entry in &mut listed {
            let system = paths::to_system(&entry.path);
            if let (EntryKind::File { .. }, Ok(meta)) = (&entry.kind, fs::symlink_metadata(&system))
            {
                entry.changed_ns = changed::of_path(&system, &meta);
            }
        }
        walk_with_earlier(root, listed)
    }

    fn walk_with_earlier(root: &str, listed: Vec<Entry>) -> Walked {
        let mut earlier = Earlier::default();
        let pages = listed.chunks(4).map(<[Entry]>::to_vec).collect();
        earlier.add(Box::new(crate::earlier::Local(pages)));
        let excludes = Excludes::new(&[], platform());
        let mut sink = Collect::default();
        let shared = Shared::default();
        let summary = Walker::new(&mut sink, &shared, &excludes, earlier, 0, SETTLE, &|| false)
            .run(&[root.to_owned()])
            .unwrap();
        Walked {
            sink,
            shared,
            summary,
        }
    }

    fn names(walked: &Walked, root: &str) -> Vec<String> {
        walked
            .sink
            .entries
            .iter()
            .map(|e| e.path.strip_prefix(root).unwrap_or(&e.path).to_owned())
            .collect()
    }

    fn tree(name: &str) -> (TempDir, String) {
        let dir = TempDir::new(name);
        let root = dir.path();
        for folder in ["b", "a/c", "a b", "empty", "node_modules/x"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        for (file, data) in [
            ("a/z.txt", "z"),
            ("a/c/1.txt", "one"),
            ("b/same.txt", "one"),
            ("a.txt", "A"),
            ("a b/q", "q"),
            ("node_modules/x/lib.js", "js"),
            ("keep.tmp", "t"),
        ] {
            fs::write(root.join(file), data).unwrap();
        }
        let path = protocol(root);
        (dir, path)
    }

    /// A source folder with the agent's folder in it, as a job over a whole drive has it.
    fn with_agent_folder(name: &str) -> (TempDir, String, Private) {
        let dir = TempDir::new(name);
        let data = dir.path().join("source").join("agent data");
        for folder in ["hooks", "trial/restored", "export/sqlite", "Documents"] {
            fs::create_dir_all(data.join(folder)).unwrap();
        }
        for file in [
            "access.json",
            "access.json.tmp",
            "journal.json",
            "trial/restored/x",
            "hooks/dump.ps1",
            "export/sqlite/1.db",
            "Documents/tax.pdf",
            "thesis.docx",
        ] {
            fs::write(data.join(file), format!("secret of {file}")).unwrap();
        }
        fs::write(dir.path().join("source/mine.txt"), "mine").unwrap();
        // Another name of the token, somewhere else in the source.
        fs::hard_link(
            data.join("access.json"),
            dir.path().join("source/copy.json"),
        )
        .unwrap();
        let private = Private::new(std::slice::from_ref(&data)).unwrap();
        // Made after the run began: known by the folder it is in.
        fs::write(data.join("access.json.new"), "secret").unwrap();
        let source = protocol(&dir.path().join("source"));
        (dir, source, private)
    }

    fn walk_keeping_out(root: &str, private: &Private) -> Walked {
        let excludes = Excludes::new(&[], platform());
        let mut sink = Collect::default();
        let shared = Shared::default();
        let earlier = Earlier::default();
        let summary = Walker::new(&mut sink, &shared, &excludes, earlier, 0, SETTLE, &|| false)
            .keeping_out(private)
            .run(&[root.to_owned()])
            .unwrap();
        Walked {
            sink,
            shared,
            summary,
        }
    }

    /// The agent's folder may be one of the operator's own, `D:\` or `/srv/data`: only what the
    /// agent writes is left out of it.
    const KEPT: [&str; 11] = [
        "",
        "/agent data",
        "/agent data/Documents",
        "/agent data/Documents/tax.pdf",
        "/agent data/export",
        "/agent data/export/sqlite",
        "/agent data/export/sqlite/1.db",
        "/agent data/hooks",
        "/agent data/hooks/dump.ps1",
        "/agent data/thesis.docx",
        "/mine.txt",
    ];

    #[test]
    fn the_agents_own_folder_is_left_out_but_for_the_hooks() {
        let (dir, root, private) = with_agent_folder("walk-own");
        let walked = walk_keeping_out(&root, &private);
        assert_eq!(names(&walked, &root), KEPT);
        assert!(walked.shared.warnings().is_empty());
        assert_eq!(walked.summary.readable, 1);
        // The folder itself named by the job: said, for not all of it is taken.
        let data = protocol(&dir.path().join("source/agent data"));
        let walked = walk_keeping_out(&data, &private);
        assert_eq!(walked.shared.warnings().len(), 1);
        assert!(!names(&walked, &data).contains(&"/access.json".to_owned()));
        assert!(names(&walked, &data).contains(&"/thesis.docx".to_owned()));
        // Named by the job itself, or through a folder below: said, and nothing taken.
        for inside in ["source/agent data/trial", "source/copy.json"] {
            let walked = walk_keeping_out(&protocol(&dir.path().join(inside)), &private);
            assert!(walked.sink.entries.is_empty(), "{inside}");
            assert_eq!(walked.shared.warnings().len(), 1, "{inside}");
        }
    }

    /// The path says nothing: a link above the job leads to the same folder.
    #[test]
    fn the_agents_own_folder_is_known_through_a_link() {
        let (dir, _, private) = with_agent_folder("walk-own-link");
        let link = dir.path().join("way");
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("source"), &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link.to_string_lossy().trim_start_matches(r"\\?\"))
            .arg(
                dir.path()
                    .join("source")
                    .to_string_lossy()
                    .trim_start_matches(r"\\?\")
            )
            .status()
            .unwrap()
            .success());
        let root = protocol(&link.join("agent data"));
        let walked = walk_keeping_out(&root, &private);
        assert_eq!(
            names(&walked, &root),
            [
                "",
                "/Documents",
                "/Documents/tax.pdf",
                "/export",
                "/export/sqlite",
                "/export/sqlite/1.db",
                "/hooks",
                "/hooks/dump.ps1",
                "/thesis.docx",
            ]
        );
    }

    /// Another program holds the file, so it would be read from the shadow copy, which is another
    /// volume: it is known before, on the live one.
    #[cfg(windows)]
    #[test]
    fn a_held_name_of_the_token_is_left_out_before_any_shadow_copy() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let (dir, root, private) = with_agent_folder("walk-own-locked");
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.path().join("source/copy.json"))
            .unwrap();
        let walked = walk_keeping_out(&root, &private);
        assert_eq!(names(&walked, &root), KEPT);
        assert!(walked.shared.warnings().is_empty());
    }

    #[test]
    fn the_order_is_that_of_compare_paths() {
        let (_dir, root) = tree("walk-order");
        let walked = walk(std::slice::from_ref(&root), &[]);
        let paths: Vec<_> = walked.sink.entries.iter().map(|e| e.path.clone()).collect();
        let mut sorted = paths.clone();
        sorted.sort_by(|a, b| compare_paths(a, b));
        assert_eq!(paths, sorted);
        assert_eq!(
            names(&walked, &root),
            [
                "",
                "/a",
                "/a/c",
                "/a/c/1.txt",
                "/a/z.txt",
                "/a b",
                "/a b/q",
                "/a.txt",
                "/b",
                "/b/same.txt",
                "/empty",
                "/keep.tmp",
                "/node_modules",
                "/node_modules/x",
                "/node_modules/x/lib.js"
            ]
        );
        assert_eq!(
            walked.summary,
            Summary {
                roots: 1,
                readable: 1,
                empty: 0
            }
        );
        let stats = walked.shared.stats();
        assert_eq!((stats.files, stats.folders, stats.bytes), (7, 8, 12));
        // "one" lies in two files, and goes over once.
        assert_eq!(walked.sink.chunks.len(), 6);
    }

    #[test]
    fn unchanged_files_are_taken_over_unread() {
        let (_dir, root) = tree("walk-earlier");
        let first = walk(std::slice::from_ref(&root), &[]);
        let next = walk_after(&root, first.sink.entries.clone());
        let kinds = |walked: &Walked| {
            let entries = walked.sink.entries.iter();
            entries
                .map(|e| (e.path.clone(), e.kind.clone(), e.modified_ns, e.mode))
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(&next), kinds(&first));
        let (stats, before) = (next.shared.stats(), first.shared.stats());
        assert_eq!((stats.files_read, stats.bytes_read), (0, 0));
        assert_eq!((stats.files, stats.bytes), (before.files, before.bytes));
        assert!(next.sink.chunks.is_empty());
        // And may be taken over once more.
        let files = next.sink.entries.iter();
        let mut files = files.filter(|e| matches!(e.kind, EntryKind::File { .. }));
        assert!(files.all(|e| e.changed_ns.is_some()));
    }

    #[test]
    fn whatever_differs_is_read() {
        type Change = fn(&mut Entry);
        let changes: [Change; 5] = [
            |e| e.modified_ns += 100,
            |e| e.changed_ns = e.changed_ns.map(|time| time + 100),
            // It was being written when it was read, or comes from an older agent.
            |e| e.changed_ns = None,
            |e| {
                e.kind = EntryKind::File {
                    size: 0,
                    chunks: Vec::new(),
                }
            },
            |e| e.kind = EntryKind::Directory,
        ];
        let (_dir, root) = tree("walk-differs");
        let path = format!("{root}/a.txt");
        let mut listed = walk(std::slice::from_ref(&root), &[]).sink.entries;
        listed = walk_after(&root, listed).sink.entries;
        for change in changes {
            let mut listed = listed.clone();
            change(listed.iter_mut().find(|e| e.path == path).unwrap());
            let next = walk_with_earlier(&root, listed);
            assert_eq!(next.shared.stats().files_read, 1);
            let size = |e: &Entry| match &e.kind {
                EntryKind::File { size, .. } => *size,
                _ => 0,
            };
            let entry = next.sink.entries.iter().find(|e| e.path == path).unwrap();
            assert_eq!(size(entry), 1);
        }
    }

    /// A drive that is not there must not look like a good backup of what was on it.
    #[test]
    fn what_is_gone_is_not_taken_over() {
        let (dir, root) = tree("walk-earlier-gone");
        let listed = walk(std::slice::from_ref(&root), &[]).sink.entries;
        fs::remove_file(dir.path().join("a.txt")).unwrap();
        fs::remove_dir_all(dir.path().join("b")).unwrap();
        let next = walk_after(&root, listed.clone());
        let names = names(&next, &root);
        assert!(!names.iter().any(|n| n == "/a.txt" || n.starts_with("/b")));
        assert_eq!(next.shared.stats().files_read, 0);

        let moved = dir.path().with_extension("moved");
        fs::rename(dir.path(), &moved).unwrap();
        let next = walk_after(&root, listed);
        fs::rename(&moved, dir.path()).unwrap();
        assert!(next.sink.entries.is_empty());
        assert_eq!(next.summary.readable, 0);
    }

    #[test]
    fn what_a_restore_left_behind_is_not_backed_up() {
        let (dir, root) = tree("walk-leftover");
        for name in [
            ".hangar-backup-restore.tmp",
            ".hangar-backup-restore.tmp.0",
            ".hangar-backup-restore.tmp.15",
            ".hangar-backup-restore.new",
            ".hangar-backup-restore.0123456789abcdef.guard",
        ] {
            fs::write(dir.path().join("a").join(name), "half").unwrap();
        }
        fs::write(dir.path().join("a/.hangar-backup"), "mine").unwrap();
        let walked = walk(std::slice::from_ref(&root), &[]);
        let names = names(&walked, &root);
        assert!(!names.iter().any(|name| name.contains("restore")));
        assert!(names.contains(&"/a/.hangar-backup".to_owned()));
        assert!(walked.shared.warnings().is_empty());
        fs::create_dir(dir.path().join(".hangar-backup-restore.new")).unwrap();
        let walked = walk(std::slice::from_ref(&root), &[]);
        assert_eq!(walked.shared.stats().files_skipped, 1);
    }

    #[test]
    fn exclusions_keep_folders_closed() {
        let (_dir, root) = tree("walk-exclude");
        let walked = walk(
            std::slice::from_ref(&root),
            &["node_modules", "*.tmp", "a b"],
        );
        let names = names(&walked, &root);
        assert!(!names
            .iter()
            .any(|n| n.contains("node_modules") || n.contains("tmp") || n.starts_with("/a b")));
        assert!(names.contains(&"/a.txt".to_owned()));
    }

    #[test]
    fn roots_are_sorted_without_duplicates_or_contained_paths() {
        let planned = plan_roots(&[
            "/b".into(),
            "/a/x".into(),
            "/a".into(),
            "/a".into(),
            "/a b".into(),
            "/b/c/d".into(),
        ]);
        assert_eq!(planned, ["/a", "/a b", "/b"]);
    }

    #[test]
    fn several_roots_come_out_in_order() {
        let (_dir, root) = tree("walk-roots");
        let paths = vec![
            format!("{root}/b"),
            format!("{root}/a"),
            format!("{root}/a/c"),
        ];
        let walked = walk(&paths, &[]);
        assert_eq!(
            names(&walked, &root),
            ["/a", "/a/c", "/a/c/1.txt", "/a/z.txt", "/b", "/b/same.txt"]
        );
    }

    #[test]
    fn a_missing_path_is_a_warning_and_not_readable() {
        let (_dir, root) = tree("walk-missing");
        let walked = walk(&[format!("{root}/nowhere"), format!("{root}/b")], &[]);
        assert_eq!(
            walked.summary,
            Summary {
                roots: 2,
                readable: 1,
                empty: 0
            }
        );
        let warnings = walked.shared.warnings();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].path, format!("{root}/nowhere"));
        assert_eq!(warnings[0].message, "Cannot be read: not found.");
        assert_eq!(walked.shared.stats().files_skipped, 1);
    }

    #[test]
    fn an_excluded_root_is_a_warning_and_not_readable() {
        let (_dir, root) = tree("walk-root-excluded");
        let walked = walk(&[format!("{root}/b")], &["b"]);
        assert!(walked.sink.entries.is_empty());
        assert_eq!(walked.summary.readable, 0);
        let warnings = walked.shared.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.starts_with("Excluded by the job"));
    }

    #[test]
    fn an_empty_folder_as_a_root_is_a_warning() {
        let (_dir, root) = tree("walk-root-empty");
        let walked = walk(&[format!("{root}/empty"), format!("{root}/b")], &[]);
        assert_eq!(
            walked.summary,
            Summary {
                roots: 2,
                readable: 1,
                empty: 1
            }
        );
        let warnings = walked.shared.warnings();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].path, format!("{root}/empty"));
        assert!(walked
            .sink
            .entries
            .iter()
            .any(|e| e.path == format!("{root}/empty")));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_or_a_pipe_as_a_root_is_a_warning_but_the_link_is_kept() {
        let (_dir, root) = tree("walk-root-link");
        let base = Path::new(&root);
        std::os::unix::fs::symlink("b", base.join("ln")).unwrap();
        let fifo = std::process::Command::new("mkfifo")
            .arg(base.join("pipe"))
            .status();
        let paths = [format!("{root}/ln"), format!("{root}/pipe")];
        let walked = walk(&paths, &[]);
        assert_eq!(walked.summary.readable, 0);
        assert!(walked.sink.entries.iter().any(|e| e.path == paths[0]));
        let messages: Vec<_> = walked
            .shared
            .warnings()
            .into_iter()
            .map(|w| w.message)
            .collect();
        assert!(messages[0].starts_with("Is a link"));
        if fifo.is_ok_and(|s| s.success()) {
            assert!(messages[1].starts_with("Is neither"));
        }
    }

    /// A sink that does something to the file system when it sees an entry.
    struct Hook<F: FnMut(&Entry)> {
        inner: Collect,
        hook: F,
    }

    impl<F: FnMut(&Entry)> Sink for Hook<F> {
        fn entry(&mut self, entry: Entry) -> Result<(), Stopped> {
            (self.hook)(&entry);
            self.inner.entry(entry)
        }
        fn chunk(&mut self, id: ChunkId, data: Vec<u8>) -> Result<(), Stopped> {
            self.inner.chunk(id, data)
        }
    }

    fn walk_with(
        root: &str,
        hook: impl FnMut(&Entry),
    ) -> (Hook<impl FnMut(&Entry)>, Shared, Summary) {
        let excludes = Excludes::new(&[], platform());
        let mut sink = Hook {
            inner: Collect::default(),
            hook,
        };
        let shared = Shared::default();
        let summary = Walker::new(
            &mut sink,
            &shared,
            &excludes,
            Earlier::default(),
            0,
            SETTLE,
            &|| false,
        )
        .run(&[root.to_owned()])
        .unwrap();
        (sink, shared, summary)
    }

    #[test]
    fn a_file_deleted_during_the_walk_is_no_warning() {
        let (dir, root) = tree("walk-deleted");
        let victim = dir.path().join("a.txt");
        let (_, shared, summary) = walk_with(&root, |entry| {
            if entry.path.ends_with("/a b") {
                let _ = fs::remove_file(&victim);
            }
        });
        assert!(shared.warnings().is_empty(), "{:?}", shared.warnings());
        assert_eq!(summary.readable, 1);
    }

    /// Somebody tidies up during the run: told, but no reason to throw the rest away.
    #[test]
    fn a_folder_deleted_during_the_walk_is_one_warning_and_the_rest_is_kept() {
        let (dir, root) = tree("walk-subfolder");
        let victim = dir.path().join("a");
        let (sink, shared, summary) = walk_with(&root, |entry| {
            if entry.path.ends_with("/a/c") {
                let _ = fs::remove_dir_all(&victim);
            }
        });
        let warned: Vec<_> = shared.warnings().into_iter().map(|w| w.path).collect();
        assert_eq!(warned, [format!("{root}/a/c"), format!("{root}/a")]);
        assert_eq!(summary.readable, 1);
        assert!(sink
            .inner
            .entries
            .iter()
            .any(|e| e.path.ends_with("/lib.js")));
    }

    #[test]
    fn a_root_that_vanishes_during_the_walk_is_lost() {
        let (dir, root) = tree("walk-vanish");
        let moved = dir.path().with_extension("moved");
        let from = dir.path().to_owned();
        let (sink, shared, summary) = walk_with(&root, |entry| {
            if entry.path.ends_with("/a") {
                let _ = fs::rename(&from, &moved);
            }
        });
        let _ = fs::rename(dir.path().with_extension("moved"), dir.path());
        assert_eq!(
            summary,
            Summary {
                roots: 1,
                readable: 0,
                empty: 0
            }
        );
        assert!(!shared.warnings().is_empty());
        assert!(sink.inner.entries.len() < 15);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_replaced_by_one_of_the_same_name_is_lost() {
        let (dir, root) = tree("walk-replaced");
        let (from, old) = (dir.path().to_owned(), dir.path().with_extension("old"));
        let (_, shared, summary) = walk_with(&root, |entry| {
            if entry.path.ends_with("/a") {
                fs::rename(&from, &old).unwrap();
                fs::create_dir(&from).unwrap();
            }
        });
        let _ = fs::remove_dir_all(dir.path().with_extension("old"));
        assert_eq!(summary.readable, 0);
        assert!(shared.warnings().iter().any(|w| w.path == root));
    }

    #[cfg(unix)]
    #[test]
    fn an_unmounted_folder_shows_at_its_end() {
        // The listing was taken, then the folder is replaced by an empty one: no child is missed
        // by name, only the identity at the end tells.
        let (dir, root) = tree("walk-unmounted");
        let (from, old) = (dir.path().join("b"), dir.path().join("b.old"));
        let (_, shared, summary) = walk_with(&root, |entry| {
            if entry.path.ends_with("/b") {
                fs::rename(&from, &old).unwrap();
                fs::create_dir(&from).unwrap();
            }
        });
        assert!(shared.warnings().iter().any(|w| w.path.ends_with("/b")));
        assert_eq!(summary.readable, 1, "the rest is there");
    }

    #[test]
    fn roots_are_compared_without_case_on_windows() {
        let planned = plan_roots_with(&["C:/a".into(), "C:/B".into()], true);
        assert_eq!(planned, ["C:/B", "C:/a"], "in the order of the file list");
        let planned = plan_roots_with(
            &[
                "c:/Users/Me".into(),
                "C:/users".into(),
                "C:/USERS".into(),
                "d:".into(),
            ],
            true,
        );
        assert_eq!(planned, ["C:/users", "D:"]);
        let exact = plan_roots_with(&["/a".into(), "/A".into()], false);
        assert_eq!(exact, ["/A", "/a"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_stored_and_never_followed() {
        let (_dir, root) = tree("walk-links");
        let base = Path::new(&root);
        std::os::unix::fs::symlink("a", base.join("to_folder")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", base.join("to_file")).unwrap();
        std::os::unix::fs::symlink("missing", base.join("dangling")).unwrap();
        let walked = walk(std::slice::from_ref(&root), &[]);
        let link = |name: &str| {
            walked
                .sink
                .entries
                .iter()
                .find(|e| e.path == format!("{root}/{name}"))
                .unwrap()
                .kind
                .clone()
        };
        assert_eq!(
            link("to_folder"),
            EntryKind::Symlink {
                target: "a".into(),
                folder: false
            }
        );
        assert_eq!(
            link("to_file"),
            EntryKind::Symlink {
                target: "/etc/hosts".into(),
                folder: false
            }
        );
        assert_eq!(
            link("dangling"),
            EntryKind::Symlink {
                target: "missing".into(),
                folder: false
            }
        );
        assert!(!walked
            .sink
            .entries
            .iter()
            .any(|e| e.path.starts_with(&format!("{root}/to_folder/"))));
        assert!(walked.shared.warnings().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn pipes_are_left_out_silently() {
        let (_dir, root) = tree("walk-fifo");
        let fifo = Path::new(&root).join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }
        let walked = walk(std::slice::from_ref(&root), &[]);
        assert!(!walked
            .sink
            .entries
            .iter()
            .any(|e| e.path.ends_with("/pipe")));
        assert!(walked.shared.warnings().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_and_folder_are_warnings() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, root) = tree("walk-denied");
        let base = Path::new(&root);
        fs::set_permissions(base.join("a.txt"), fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(base.join("empty"), fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(base.join("a.txt")).is_ok() {
            return; // running as root
        }
        let walked = walk(std::slice::from_ref(&root), &[]);
        fs::set_permissions(base.join("empty"), fs::Permissions::from_mode(0o755)).unwrap();
        let warned: Vec<_> = walked
            .shared
            .warnings()
            .into_iter()
            .map(|w| w.path)
            .collect();
        assert_eq!(warned, [format!("{root}/a.txt"), format!("{root}/empty")]);
        assert_eq!(walked.shared.stats().files_skipped, 2);
        assert!(!walked
            .sink
            .entries
            .iter()
            .any(|e| e.path.ends_with("a.txt")));
        assert!(walked
            .sink
            .entries
            .iter()
            .any(|e| e.path.ends_with("/empty")));
        assert_eq!(walked.summary.readable, 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_no_text_is_a_warning() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let (_dir, root) = tree("walk-bytes");
        let odd = Path::new(&root).join(OsStr::from_bytes(b"bad\xffname"));
        if fs::write(&odd, b"x").is_err() {
            return; // the file system refuses such names
        }
        let walked = walk(std::slice::from_ref(&root), &[]);
        assert_eq!(walked.shared.warnings().len(), 1);
        assert_eq!(walked.shared.stats().files_skipped, 1);
        assert!(walked
            .sink
            .entries
            .iter()
            .any(|e| e.path.ends_with("/keep.tmp")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn virtual_folders_are_skipped_unless_named() {
        let excludes = Excludes::new(&[], platform());
        let mut sink = Collect::default();
        let shared = Shared::default();
        let mut walker = Walker::new(
            &mut sink,
            &shared,
            &excludes,
            Earlier::default(),
            0,
            SETTLE,
            &|| false,
        );
        assert!(walker.virtual_folder("/proc"));
        assert!(walker.virtual_folder("/run"));
        assert!(!walker.virtual_folder("/home"));
        assert!(!walker.virtual_folder("/proc/1"));
        walker.named.insert("/proc".into());
        assert!(!walker.virtual_folder("/proc"));
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_not_entered() {
        let (_dir, root) = tree("walk-junction");
        let junction = Path::new(&root).join("jump");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(Path::new(&root).join("a"))
            .output();
        if !made.is_ok_and(|out| out.status.success()) {
            return;
        }
        let walked = walk(std::slice::from_ref(&root), &[]);
        assert!(walked
            .sink
            .entries
            .iter()
            .any(|e| e.path == format!("{root}/jump")));
        assert!(!walked
            .sink
            .entries
            .iter()
            .any(|e| e.path.starts_with(&format!("{root}/jump/"))));
        let link = walked
            .sink
            .entries
            .iter()
            .find(|e| e.path == format!("{root}/jump"))
            .unwrap();
        assert!(matches!(link.kind, EntryKind::Symlink { folder: true, .. }));
    }

    #[cfg(windows)]
    #[test]
    fn hidden_and_system_files_say_so() {
        let (_dir, root) = tree("walk-hidden");
        let file = Path::new(&root).join("keep.tmp");
        let made = std::process::Command::new("attrib")
            .args(["+h", "+s", "+r"])
            .arg(&file)
            .output();
        if !made.is_ok_and(|out| out.status.success()) {
            return;
        }
        let walked = walk(std::slice::from_ref(&root), &[]);
        let entry = walked
            .sink
            .entries
            .iter()
            .find(|e| e.path.ends_with("/keep.tmp"))
            .unwrap();
        assert!(entry.hidden && entry.system && entry.readonly);
        assert_eq!((entry.mode, entry.uid, entry.gid), (None, None, None));
        let _ = std::process::Command::new("attrib")
            .args(["-h", "-s", "-r"])
            .arg(&file)
            .output();
    }

    #[cfg(unix)]
    #[test]
    fn owner_and_mode_come_along() {
        use std::os::unix::fs::MetadataExt;
        let (_dir, root) = tree("walk-owner");
        let walked = walk(std::slice::from_ref(&root), &[]);
        let meta = fs::metadata(format!("{root}/a.txt")).unwrap();
        let entry = walked
            .sink
            .entries
            .iter()
            .find(|e| e.path.ends_with("/a.txt"))
            .unwrap();
        assert_eq!((entry.uid, entry.gid), (Some(meta.uid()), Some(meta.gid())));
        assert_eq!(entry.mode, Some(meta.mode() & 0o7777));
        assert!(!entry.hidden && !entry.system);
    }

    #[test]
    fn the_files_of_windows_memory_are_never_asked_of_a_shadow_copy() {
        for path in ["C:/pagefile.sys", "d:/HIBERFIL.SYS", "E:/swapfile.sys"] {
            assert!(keeps_to_itself(path), "{path}");
        }
        for path in [
            "C:/data/pagefile.sys",
            "C:/pagefile.sys.txt",
            "/pagefile.sys",
            "C:",
        ] {
            assert!(!keeps_to_itself(path), "{path}");
        }
    }

    #[test]
    fn the_warning_for_a_locked_file_is_one_sentence() {
        for reason in [
            "the agent needs administrator or system rights to make shadow copies",
            "access denied",
            "access denied.",
        ] {
            let text = no_shadow(reason).message;
            assert_eq!(text.matches("Cannot be read").count(), 1, "{text}");
            assert!(text.ends_with('.') && !text.ends_with(".."), "{text}");
            assert_eq!(text.matches('.').count(), 1, "{text}");
        }
    }

    /// A range of the file is locked, which shows only after the chunks in front of it were read. What
    /// was counted for them is not counted a second time, and there is one warning.
    #[cfg(windows)]
    #[test]
    fn a_range_that_is_locked_mid_file_is_counted_once() {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
        use windows_sys::Win32::System::IO::OVERLAPPED;
        let _turn = crate::testutil::vss_lock();
        let dir = TempDir::new("walk-range");
        let size = 12 * 1024 * 1024;
        let data: Vec<u8> = (0..size as u64)
            .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let file = dir.path().join("big.bin");
        fs::write(&file, &data).unwrap();
        let holder = fs::OpenOptions::new().write(true).open(&file).unwrap();
        // SAFETY: the zeroed structure is a value of every field; the offset is set below.
        let mut at: OVERLAPPED = unsafe { std::mem::zeroed() };
        at.Anonymous.Anonymous.Offset = (size - 4096) as u32;
        // SAFETY: the handle is open for as long as `holder`, and `at` lives through the call, which
        // waits for no other program: the range is free.
        let locked = unsafe {
            LockFileEx(
                holder.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK,
                0,
                4096,
                0,
                &raw mut at,
            )
        };
        assert_ne!(locked, 0, "the range is locked");
        let root = protocol(dir.path());
        let walked = walk(std::slice::from_ref(&root), &[]);
        drop(holder);
        let stats = walked.shared.stats();
        assert!(stats.bytes_read <= size as u64, "{stats:?}");
        let path = format!("{root}/big.bin");
        let warnings = walked.shared.warnings();
        if walked.sink.entries.iter().any(|e| e.path == path) {
            // A shadow copy read it whole.
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(stats.bytes_read, size as u64);
        } else {
            assert!(
                !crate::testutil::vss_required(),
                "a shadow copy is required here: {warnings:?}"
            );
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert_eq!(warnings[0].path, path);
            assert!(
                warnings[0].message.contains("no shadow copy"),
                "{warnings:?}"
            );
            assert_eq!(stats.bytes_read, 0, "what was read is taken back");
        }
    }

    /// A file another program holds open. With the right to make a shadow copy (the CI runner has it)
    /// it is backed up as it was; without, it is skipped and the warning says why.
    #[cfg(windows)]
    #[test]
    fn a_locked_file_is_read_from_a_shadow_copy_or_reported() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let _turn = crate::testutil::vss_lock();
        let dir = TempDir::new("walk-locked");
        fs::write(dir.path().join("free.txt"), "free").unwrap();
        fs::write(dir.path().join("locked.txt"), "locked content").unwrap();
        let holder = fs::OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(dir.path().join("locked.txt"))
            .unwrap();
        let root = protocol(dir.path());
        let walked = walk(std::slice::from_ref(&root), &[]);
        drop(holder);
        let paths: Vec<_> = walked.sink.entries.iter().map(|e| e.path.clone()).collect();
        assert!(paths.contains(&format!("{root}/free.txt")));
        let locked = format!("{root}/locked.txt");
        let warnings = walked.shared.warnings();
        if paths.contains(&locked) {
            assert!(warnings.is_empty(), "{warnings:?}");
            assert_eq!(walked.sink.chunks.len(), 2, "both files have a chunk");
            assert_eq!(walked.shared.stats().files_skipped, 0);
        } else {
            assert!(
                !crate::testutil::vss_required(),
                "a shadow copy is required here: {warnings:?}"
            );
            let [warning] = warnings.try_into().unwrap();
            assert_eq!(warning.path, locked);
            assert!(warning.message.contains("no shadow copy"), "{warning:?}");
            assert_eq!(walked.shared.stats().files_skipped, 1);
        }
    }

    #[test]
    fn a_stop_ends_the_walk() {
        let (_dir, root) = tree("walk-stop");
        let excludes = Excludes::new(&[], platform());
        let mut sink = Collect::default();
        let shared = Shared::default();
        let result = Walker::new(
            &mut sink,
            &shared,
            &excludes,
            Earlier::default(),
            0,
            SETTLE,
            &|| true,
        )
        .run(&[root]);
        assert_eq!(result, Err(Stopped));
    }
}
