//! One restore: reads the part of the file list the order names, page by page, and writes it.
//!
//! The file list is untrusted: it may come from another device. It has to be sorted, names nothing
//! twice and nothing that was not asked for, and everything in a folder follows that folder.
//! Because every folder on the way is held open ([`crate::place`]), no link is followed under a
//! name from the list, whether it comes from there or lies there already.
//!
//! A file gets its name only once it is complete: it is written beside its place and moved there.
//! A folder gets its time and permissions when everything in it is done. Until then a marker in it
//! says what for a restore made it, for the case that the agent is cut off and goes on later, be it with
//! this order or a new one for the same place. A folder that was made for something else counts as one
//! that was there: somebody may have given it this name.

use crate::shared::Said;
use hangar_backup_protocol::reason;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;

use hangar_backup_protocol::agent::{
    select, CommandResult, Existing, Platform, RestoreCount, RestoreOrder, RestoreTarget, Selection,
};
use hangar_backup_protocol::copy::{copy_name, is_copy_suffix, MAX_COPIES};
use hangar_backup_protocol::{
    compare_paths, fold_case, is_below, rest_below, validate_path, ChunkId, ChunkRef, Entry,
    EntryKind, Warning, MAX_WARNINGS,
};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use crate::api::{Api, ApiError};
use crate::control::{Control, Halt};
use crate::device::platform;
use crate::fetch::{FetchError, Fetcher};
use crate::log::log;
use crate::paths;
use crate::place::{self, Dir, Found, Handover, Key, Kind, Lacking, PlaceError};

mod finish;

use finish::{Finishers, Job, Outcome, Pending};

/// What is being written, until it gets its name. The same for every order, so the next one clears
/// away what an earlier one left. An agent works on one restore at a time.
const TEMPORARY: &str = ".hangar-backup-restore.tmp";
/// In a folder a restore made and has not finished; what is in it says what for, see
/// [`Restorer::purpose`].
const MARKER: &str = ".hangar-backup-restore.new";

/// Why a restore ends before its list does.
#[derive(Debug, thiserror::Error)]
enum End {
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("the file list is not in order")]
    List,
    #[error("the disk is full")]
    DiskFull,
}

fn ended_early(why: String) -> Said {
    Said::about(reason::ENDED_EARLY, why.clone(), why)
}

/// Why one entry was not restored, or the whole restore ends.
enum Trouble {
    Place(PlaceError),
    Said(Said),
    End(End),
}

impl From<PlaceError> for Trouble {
    fn from(error: PlaceError) -> Self {
        Self::Place(error)
    }
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Place(error.into())
    }
}

/// Shared with the thread that writes: while one that was left behind lives, no other restore of
/// files begins. It names the file that thread is at.
pub type Lane = Arc<Mutex<String>>;

/// What the admin is told then. The file is named here and never in the log.
pub(crate) fn still_waiting(lane: &Lane) -> Option<Said> {
    (Arc::strong_count(lane) > 1).then(|| {
        let file = lane.lock().unwrap_or_else(PoisonError::into_inner);
        let text = format!(
            "An earlier restore still waits for \"{file}\", which another program holds. Close that \
             program, or restart the computer, and give the order again."
        );
        Said::about(reason::RESTORE_WAITS, file.clone(), text)
    })
}

/// Runs an order to its end. `Ok(None)` when there is nobody to tell: the order was withdrawn, or
/// the agent stops and gets the order again when it is back.
pub async fn execute(
    api: &Api,
    command: i64,
    order: RestoreOrder,
    control: Arc<Control>,
    places: place::Places,
    lane: &Lane,
) -> Result<Option<CommandResult>, ApiError> {
    let failed = |said: Said| Ok(Some(said.failed()));
    let other_platform = || {
        let text = "The files are from another platform and have no original place here.";
        failed(Said::new(reason::OTHER_PLATFORM, text))
    };
    match &order.target {
        RestoreTarget::Original | RestoreTarget::Moved { .. } if order.platform != platform() => {
            return other_platform();
        }
        RestoreTarget::Folder { path } if place::split(path).is_none() => {
            let text = "The folder is not a path of this device.";
            return failed(Said::new(reason::TARGET_UNUSABLE, text));
        }
        RestoreTarget::Moved { from, to }
            if [from, to]
                .iter()
                .any(|path| validate_path(path).is_err() || place::split(path).is_none()) =>
        {
            let text = "The folders to move are not paths of this device.";
            return failed(Said::new(reason::TARGET_UNUSABLE, text));
        }
        RestoreTarget::Original | RestoreTarget::Folder { .. } | RestoreTarget::Moved { .. } => {}
    }
    if let Some(said) = still_waiting(lane) {
        return failed(said);
    }
    let budget = move || place::Budget::keeping_out(&places);
    let work = (order, Listing::Asked);
    let written = write(api, command, work, control, budget, Some(api), lane).await?;
    let Some(written) = written else {
        return Ok(None);
    };
    Ok(match written {
        Written::Done(tally) => Some(tally.result()),
        Written::Failed(end, mut tally) => Some(CommandResult::Failed {
            message: format!(
                "Ended early: {}. {} files were restored before.",
                end.message, tally.files
            ),
            reason: Some(end.reason),
            warnings: tally.all_warnings(),
        }),
    })
}

/// Where the thread that writes gets the file list from.
pub(crate) enum Listing {
    /// Page by page from the server.
    Asked,
    /// These entries and nothing else, sorted: what the caller has checked is what gets written.
    Given(Vec<Entry>),
}

/// How the thread that writes ended.
pub(crate) enum Written {
    Done(Tally),
    Failed(Said, Tally),
}

/// Writes what the order names on a thread of its own, and tells `tell` meanwhile how far that is,
/// also while the thread waits for the system. `Ok(None)` when there is nobody to answer.
pub(crate) async fn write(
    api: &Api,
    command: i64,
    (order, listing): (RestoreOrder, Listing),
    control: Arc<Control>,
    budget: impl FnOnce() -> place::Budget + Send + 'static,
    tell: Option<&Api>,
    lane: &Lane,
) -> Result<Option<Written>, ApiError> {
    let handle = Handle::current();
    let fetcher = Fetcher::new(api.clone(), control.clone(), handle.clone(), command);
    let source = Source {
        api: api.clone(),
        control: control.clone(),
        handle,
        command,
    };
    let count = Arc::new(Mutex::new(RestoreCount {
        files: 0,
        bytes: 0,
        kept: 0,
        failed: 0,
    }));
    let (sender, mut ended) = oneshot::channel();
    let (shared, held) = (count.clone(), lane.clone());
    // Not one of the runtime's threads, so a stop of the agent does not wait for one that the
    // system does not let go of. Windows still ends the process only once that wait is over.
    let started = std::thread::Builder::new()
        .name("restore".into())
        .spawn(move || {
            let mut restorer = Restorer::new(order, fetcher, shared, &source, budget());
            restorer.lane = held;
            let end = restorer.run(&source, listing);
            let tally = std::mem::take(&mut restorer.tally);
            // Free before the answer is, so the next order finds the lane empty.
            drop(restorer);
            let _ = sender.send((end, tally));
        });
    let lost = || {
        Written::Failed(
            ended_early("the thread that writes the files failed".to_owned()),
            Tally::default(),
        )
    };
    if started.is_err() {
        return Ok(Some(lost()));
    }
    let mut ticks = tokio::time::interval(api.timing().progress_interval);
    ticks.tick().await;
    let mut tell = tell;
    let done = loop {
        tokio::select! {
            done = &mut ended => break done,
            _ = control.wait() => {
                // A moment to close what is open; a thread the system holds is left behind.
                let limit = api.timing().final_limit;
                match tokio::time::timeout(limit, &mut ended).await {
                    Ok(done) => break done,
                    Err(_) => {
                        log(format!("restore {command} is left waiting for a file that is held"));
                        return Ok(None);
                    }
                }
            }
            _ = ticks.tick() => {
                let Some(api) = tell else {
                    continue;
                };
                let now = *count.lock().unwrap_or_else(PoisonError::into_inner);
                match api.restore_progress(command, &now, &control).await {
                    // Withdrawn: it ends here and now instead of with the next chunk.
                    Err(error) if error.status() == Some(409) => control.halt(Halt::Cancelled),
                    // A server without the route; the progress is a courtesy.
                    Err(error) if matches!(error.status(), Some(404 | 405)) => tell = None,
                    Err(ApiError::Removed) => {
                        control.halt(Halt::Cancelled);
                        return Err(ApiError::Removed);
                    }
                    Ok(()) | Err(_) => {}
                }
            }
        }
    };
    let Ok((end, tally)) = done else {
        return Ok(Some(lost()));
    };
    match end {
        Ok(()) => Ok(Some(Written::Done(tally))),
        Err(End::Api(ApiError::Halted(_))) => Ok(None),
        // Withdrawn or answered: the server does not wait for anything.
        Err(End::Api(error)) if error.status() == Some(409) => Ok(None),
        // The server speaks another version now. The order waits until the two fit again.
        Err(End::Api(ApiError::Protocol)) => Ok(None),
        Err(End::Api(error @ ApiError::Removed)) => Err(error),
        Err(end @ End::DiskFull) => {
            let said = Said::new(reason::DISK_FULL, end.to_string());
            Ok(Some(Written::Failed(said, tally)))
        }
        Err(end) => Ok(Some(Written::Failed(ended_early(end.to_string()), tally))),
    }
}

/// The file list on the server.
#[derive(Clone)]
struct Source {
    api: Api,
    control: Arc<Control>,
    handle: Handle,
    command: i64,
}

/// What many entries share and is told only once.
#[derive(Default)]
struct Note {
    first: String,
    count: u64,
}

#[derive(Default)]
pub(crate) struct Tally {
    pub(crate) files: u64,
    bytes: u64,
    kept: u64,
    failed: u64,
    pub(crate) warnings: Vec<Warning>,
    owners: Note,
    specials: Note,
    /// The folder restored into, when it is not the user's alone. Told once.
    exposed: Option<String>,
}

/// A folder on the way to the original place, or to a new home, was missing.
const MADE_ABOVE: &str = if cfg!(windows) {
    "A folder above this was missing. It was made with the permissions of the one it is in; check them."
} else {
    "A folder above this was missing. It was made for the agent's user only; check its permissions."
};

/// A folder that was there before the restore: on Windows one that is open to whoever signs in,
/// which a folder of one account is not; on Unix one of another user.
const EXPOSED: &str = if cfg!(windows) {
    "The folder was there and everyone who can sign in to this computer may open it, so they can read what was restored into it. Restore into a folder of your own, or restrict who may open this one."
} else {
    "The folder was there and belongs to another user, who can change what is in it."
};

/// Whoever may write above a folder can give it the name of another one, see [`Lacking::rights`].
const RIGHTS_LEFT: &str = "The folder was there and may not be the one that was backed up, so it keeps its owner, permissions and time.";

impl Note {
    fn add(&mut self, path: &str) {
        if self.count == 0 {
            path.clone_into(&mut self.first);
        }
        self.count += 1;
    }
}

impl Tally {
    fn warn(&mut self, path: &str, said: Said) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(said.warning(path));
        }
    }

    fn fail(&mut self, path: &str, said: Said) {
        self.failed += 1;
        self.warn(path, said);
    }

    fn note(&mut self, path: &str, lacking: Lacking) {
        if lacking.owner {
            self.owners.add(path);
        }
        if lacking.special {
            self.specials.add(path);
        }
    }

    fn all_warnings(&mut self) -> Vec<Warning> {
        let notes = [
            (
                std::mem::take(&mut self.owners),
                reason::OWNER_NOT_KEPT,
                "The owner is not the one it had: the agent may not set it, or the files are from another device.",
            ),
            (
                std::mem::take(&mut self.specials),
                reason::SPECIAL_LEFT_OUT,
                "The permission to run as its owner or group was left out for safety.",
            ),
        ];
        let exposed = self.exposed.take();
        // They stand for many, so they must not fall off the end.
        self.warnings.truncate(MAX_WARNINGS - notes.len() - 1);
        for (note, code, text) in notes {
            if note.count > 0 {
                let text = format!("{text} Entries like this: {}.", note.count);
                let said = Said::about(code, note.count.to_string(), text);
                self.warn(&note.first, said);
            }
        }
        if let Some(folder) = exposed {
            let code = match cfg!(windows) {
                true => reason::FOLDER_OPEN_TO_ALL,
                false => reason::FOLDER_OF_ANOTHER,
            };
            self.warn(&folder, Said::about(code, folder.clone(), EXPOSED));
        }
        std::mem::take(&mut self.warnings)
    }

    fn count(&self) -> RestoreCount {
        RestoreCount {
            files: self.files,
            bytes: self.bytes,
            kept: self.kept,
            failed: self.failed,
        }
    }

    fn result(mut self) -> CommandResult {
        CommandResult::Restored {
            warnings: self.all_warnings(),
            files: self.files,
            bytes: self.bytes,
            kept: self.kept,
            failed: self.failed,
        }
    }
}

/// What a folder gets once everything in it is done.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Finish {
    Nothing,
    /// It was as backed up, and what this restore puts into it should not change its time.
    Time,
    Everything,
}

/// A folder that is open because the list is inside it.
struct Frame {
    /// In the snapshot.
    path: String,
    dir: Dir,
    /// Its own entry when the list brought it along.
    entry: Option<Entry>,
    /// It was not there before.
    new: bool,
    finish: Finish,
    /// Holds the marker that a restore made it and did not finish it yet.
    marked: bool,
    /// What entries of the list have met here, with their names. No two of them may mean the same
    /// file: the second would replace the first, or pass for restored.
    taken: HashMap<Key, String>,
}

impl Frame {
    /// What is there under a name that this restore may use.
    fn look(&self, name: &str) -> Result<Option<Found>, Trouble> {
        let found = place::find(&self.dir, name)?;
        let earlier = found.as_ref().and_then(|found| {
            let earlier = self.taken.get(&found.key)?;
            let other = found.linked && earlier.to_lowercase() != name.to_lowercase();
            (!other).then_some(earlier)
        });
        match earlier {
            Some(_) => Err(Trouble::Said(Said::new(
                reason::NAME_CLASH,
                "Not restored: to this system it has the same name as another entry.",
            ))),
            None => Ok(found),
        }
    }

    fn remember(&mut self, name: &str) -> Result<(), Trouble> {
        if let Some(found) = self.dir.look(name)? {
            self.taken.insert(found.key, name.to_owned());
        }
        Ok(())
    }
}

/// A name that something from the backup is written under.
struct Slot {
    name: String,
    /// The name of a copy beside what is there, not the name from the backup.
    copy: bool,
    /// Nothing was under the name when it was looked at.
    fresh: bool,
}

/// Whether what lies there is the file or link that the backup has: the same size, for a file,
/// and the same time. The content is not read: a file that was changed and given its old size and
/// time again counts as the same. Nothing needs to be written for it.
/// What a restore says of a place that cannot be written.
fn placed(error: &PlaceError) -> Said {
    let text = format!("Not restored: {error}.");
    let code = match error {
        _ if error.is_own() => reason::OWN_FOLDER,
        PlaceError::Link | PlaceError::NotFolder => reason::IN_THE_WAY,
        PlaceError::Name => reason::NAME_UNUSABLE,
        PlaceError::Short => reason::NAME_CLASH,
        PlaceError::Deep => reason::TOO_DEEP,
        PlaceError::Io(_) => return Said::about(reason::WRITE_FAILED, error.to_string(), text),
    };
    Said::new(code, text)
}

fn is_same(entry: &Entry, found: &Found) -> bool {
    let kind = match &entry.kind {
        EntryKind::File { size, .. } => found.kind == Kind::File && found.size == *size,
        EntryKind::Symlink { .. } => found.kind == Kind::Link,
        EntryKind::Directory => false,
    };
    kind && found.modified_ns == entry.modified_ns
}

enum Place {
    /// The entry is where its path starts, such as a drive or the chosen folder; whether it is
    /// new.
    Start(Dir, bool),
    /// A name in the open folder.
    In(String),
}

struct Restorer {
    order: RestoreOrder,
    /// Where the thread that tells the server reads how far this is.
    count: Arc<Mutex<RestoreCount>>,
    control: Arc<Control>,
    fetcher: Fetcher,
    tally: Tally,
    /// Small new files of the open folder that are not in their place yet. Before `stack`: dropping
    /// them waits for the threads, which write into the folders that `stack` holds.
    finishers: Finishers,
    stack: Vec<Frame>,
    /// Chosen paths the list has not named yet.
    missing: HashSet<String>,
    /// The last entry, and whether it was a folder.
    last: Option<(String, bool)>,
    /// The folders that could not be opened and that the list is still in: nothing below them can
    /// be restored. With what each entry below is told, if anything.
    blocked: Vec<(String, Option<Said>)>,
    /// A page was damaged, so folders may be missing from the list.
    gap: bool,
    /// What waiting for files that other programs hold has cost so far.
    budget: place::Budget,
    /// Where files and links go in or below the folder that others are moved to. A file that was
    /// there in the backup and one that is moved there must not become one.
    met: HashSet<[u8; 16]>,
    lane: Lane,
}

impl Restorer {
    fn new(
        order: RestoreOrder,
        fetcher: Fetcher,
        count: Arc<Mutex<RestoreCount>>,
        source: &Source,
        budget: place::Budget,
    ) -> Self {
        let budget = match order.no_links {
            true => budget.without_links(),
            false => budget,
        };
        Self {
            missing: order.paths.iter().cloned().collect(),
            order,
            count,
            control: source.control.clone(),
            fetcher,
            tally: Tally::default(),
            stack: Vec::new(),
            last: None,
            blocked: Vec::new(),
            gap: false,
            budget,
            met: HashSet::new(),
            lane: Lane::default(),
            finishers: Finishers::default(),
        }
    }

    fn run(&mut self, source: &Source, listing: Listing) -> Result<(), End> {
        let end = match listing {
            Listing::Asked => self.pages(source),
            Listing::Given(entries) => self.page(0, &entries),
        };
        // What is on the way gets its name, or not, before anything is done with its folder.
        let settled = self.settle();
        let end = end.and(settled);
        // Also after an early end: the folders made so far get what belongs to them. But when the
        // order comes again, they stay marked and open for what is still missing in them.
        let comes_again = match &end {
            Err(End::Api(ApiError::Halted(reason))) => *reason != Halt::Cancelled,
            Err(End::Api(ApiError::Protocol)) => true,
            _ => false,
        };
        while let Some(frame) = self.stack.pop() {
            if !(comes_again && frame.marked) {
                self.close(frame);
            }
        }
        end?;
        let mut missing: Vec<String> = self.missing.drain().collect();
        missing.sort_unstable();
        for path in missing {
            let said = match self.gap {
                true => Said::new(
                    reason::BACKUP_DAMAGED,
                    "Not found, but a part of the file list is damaged.",
                ),
                false => Said::new(reason::NOT_IN_BACKUP, "The backup does not have this."),
            };
            self.tally.fail(&path, said);
        }
        Ok(())
    }

    /// Notes how far the restore is, and ends it when it is to stop.
    fn report(&mut self) -> Result<(), End> {
        *self.count.lock().unwrap_or_else(PoisonError::into_inner) = self.tally.count();
        self.halted()
    }

    /// Asked again right before something is written: the wait before may have been long, and the
    /// order withdrawn meanwhile.
    fn halted(&self) -> Result<(), End> {
        match self.control.halted() {
            Some(reason) => Err(ApiError::Halted(reason).into()),
            None => Ok(()),
        }
    }

    fn pages(&mut self, source: &Source) -> Result<(), End> {
        let mut next = Some(0);
        while let Some(page) = next {
            let asked = source
                .api
                .restore_entries(source.command, page, &source.control);
            let answer = match source.handle.block_on(asked) {
                Ok(answer) => answer,
                Err(error) if error.status() == Some(410) => {
                    // So the warnings keep the order of the list.
                    self.settle()?;
                    self.gap = true;
                    let text = "A part of the file list is damaged; files are missing without being named.";
                    self.tally.fail("", Said::new(reason::BACKUP_DAMAGED, text));
                    next = page.checked_add(1);
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if answer.page < page || answer.next_page.is_some_and(|next| next <= answer.page) {
                return Err(End::List);
            }
            next = answer.next_page;
            self.page(answer.page, &answer.entries)?;
        }
        Ok(())
    }

    fn page(&mut self, page: u32, entries: &[Entry]) -> Result<(), End> {
        // Where the chunks of each entry begin among those of the page.
        let mut starts = Vec::with_capacity(entries.len() + 1);
        let mut chunks: Vec<ChunkRef> = Vec::new();
        for entry in entries {
            starts.push(chunks.len());
            if let EntryKind::File { chunks: own, .. } = &entry.kind {
                chunks.extend(own);
            }
        }
        starts.push(chunks.len());
        self.fetcher.turn_to(page, chunks);
        for (index, entry) in entries.iter().enumerate() {
            let selection = self.check(entry)?;
            if let Some(told) = self.blocked_by(&entry.path) {
                self.settle()?;
                match told {
                    Some(told) => self.tally.fail(&entry.path, told.clone()),
                    None => self.tally.failed += 1,
                }
                continue;
            }
            if (self.stack.last()).is_some_and(|frame| !is_below(&entry.path, &frame.path)) {
                self.settle()?;
            }
            while let Some(frame) = self
                .stack
                .pop_if(|frame| !is_below(&entry.path, &frame.path))
            {
                self.close(frame);
            }
            let ahead = self.surely_needed(entries, index);
            self.restore(entry, selection, starts[index]..starts[ahead])?;
        }
        Ok(())
    }

    /// Up to which entry everything is going to be written, so its chunks can be asked for early.
    fn surely_needed(&self, entries: &[Entry], index: usize) -> usize {
        if self.order.existing == Existing::Overwrite {
            return entries.len();
        }
        // In a folder that was not there before, nothing can be there already.
        let Some(new) = self.stack.iter().find(|frame| frame.new) else {
            return index + 1;
        };
        let rest = &entries[index..];
        index + rest.partition_point(|entry| is_below(&entry.path, &new.path))
    }

    /// The list must be what `docs/http-api.md` promises.
    fn check(&mut self, entry: &Entry) -> Result<Selection, End> {
        entry.validate().map_err(|_| End::List)?;
        let path = entry.path.as_str();
        if let Some((last, folder)) = &self.last {
            if compare_paths(last, path).is_ge() || (!folder && is_below(path, last)) {
                return Err(End::List);
            }
        }
        // Drives and shares belong to Windows, `/a` does not.
        let windows = !path.starts_with('/') || path.starts_with("//");
        if windows != (self.order.platform == Platform::Windows) {
            return Err(End::List);
        }
        let selection = select(&self.order.paths, entry).ok_or(End::List)?;
        self.missing.remove(path);
        self.last = Some((path.to_owned(), entry.kind == EntryKind::Directory));
        Ok(selection)
    }

    /// Whether the entry lies in a folder that could not be opened, and what to say of it.
    fn blocked_by(&mut self, path: &str) -> Option<Option<Said>> {
        // The list is sorted: what it has left it does not come back to.
        self.blocked.retain(|(folder, _)| is_below(path, folder));
        // A folder that failed on the way to what is moved does not stand in the way of that.
        let moved = self.moved(path).is_some();
        let mut inner = self.blocked.iter().rev();
        let found = inner.find(|(folder, _)| !moved || self.moved(folder).is_some());
        found.map(|(_, told)| told.clone())
    }

    /// `chunks` starts with those of the entry and ends where the next ones may not be needed.
    fn restore(
        &mut self,
        entry: &Entry,
        selection: Selection,
        chunks: Range<usize>,
    ) -> Result<(), End> {
        let target = self.target(&entry.path);
        *self.lane.lock().unwrap_or_else(PoisonError::into_inner) = target;
        let Err(trouble) = self.write(entry, selection, chunks) else {
            return self.report();
        };
        // So the warnings keep the order of the list.
        self.settle()?;
        // Each entry below is told as well, not only the folder.
        let own = matches!(&trouble, Trouble::Place(error) if error.is_own());
        let said = match trouble {
            Trouble::End(end) => return Err(end),
            Trouble::Place(error) if error.is_full() => return Err(End::DiskFull),
            Trouble::Place(error) => placed(&error),
            Trouble::Said(said) => said,
        };
        self.tally.fail(&entry.path, said.clone());
        if entry.kind == EntryKind::Directory {
            self.blocked.push((entry.path.clone(), own.then_some(said)));
        }
        self.report()
    }

    fn write(
        &mut self,
        entry: &Entry,
        selection: Selection,
        chunks: Range<usize>,
    ) -> Result<(), Trouble> {
        // Folders and links, and whatever leads to another folder, wait for the files on the way.
        let here = (self.stack.last()).is_some_and(|top| parent(&entry.path) == Some(&top.path));
        if !(here && matches!(entry.kind, EntryKind::File { .. })) {
            self.settle().map_err(Trouble::End)?;
        }
        if entry.kind == EntryKind::Directory && self.stack.len() >= place::deepest() {
            return Err(PlaceError::Deep.into());
        }
        let name = match self.locate(&entry.path)? {
            Place::In(name) if is_own_name(&name) => return Err(PlaceError::Name.into()),
            Place::In(name) => name,
            Place::Start(dir, new) if entry.kind == EntryKind::Directory => {
                let finish = match self.overwrites(selection) {
                    true => Finish::Everything,
                    false => Finish::Nothing,
                };
                return self.push(entry, dir, new, finish);
            }
            Place::Start(..) => return Err(PlaceError::NotFolder.into()),
        };
        match &entry.kind {
            EntryKind::Directory => self.folder(entry, selection, &name),
            EntryKind::File { chunks: own, .. } => self.file(entry, &name, own.len(), chunks),
            EntryKind::Symlink { target, folder } => self.link(entry, &name, target, *folder),
        }
    }

    /// The open folder an entry belongs into is on top of the stack afterwards.
    fn locate(&mut self, path: &str) -> Result<Place, Trouble> {
        let moved = self.moved(path);
        // The folder that is moved is not in the one its path names.
        let root = moved.as_ref().is_some_and(Vec::is_empty);
        if let (Some(top), Some(parent), false) = (self.stack.last(), parent(path), root) {
            if top.path == parent {
                return Ok(Place::In(paths::file_name(path).to_owned()));
            }
            // The list names every folder before what is in it.
            if top.entry.is_some() && !self.gap {
                return Err(Trouble::End(End::List));
            }
        }
        // What lies above the first entry does not come with the list.
        let target = self.target(path);
        // A folder that the admin named and `path` goes below; none at its original place.
        let chosen = match &self.order.target {
            RestoreTarget::Folder { path } => Some(path),
            RestoreTarget::Moved { to, .. } if moved.is_some() => Some(to),
            RestoreTarget::Original | RestoreTarget::Moved { .. } => None,
        };
        let (start, names) = match chosen {
            // Only the chosen folder is the admin's word, the rest is from the list.
            Some(folder) => {
                let names = target[folder.len()..].split('/');
                (
                    folder.clone(),
                    names.filter(|name| !name.is_empty()).collect(),
                )
            }
            None => {
                let (start, names) = place::split(&target).ok_or(PlaceError::Name)?;
                (start.to_owned(), names)
            }
        };
        let elsewhere = chosen.is_some();
        // A folder to restore into is made for the agent's user; a new home is not.
        let private = matches!(self.order.target, RestoreTarget::Folder { .. });
        let Some((name, above)) = names.split_last() else {
            // A drive, or the folder that was chosen as the target.
            let resolved = place::resolve(&start, private, &self.budget)?;
            if resolved.exposed && elsewhere {
                self.expose();
            }
            if resolved.made_above && !private {
                self.tally
                    .warn(path, Said::new(reason::MADE_ABOVE, MADE_ABOVE));
            }
            return Ok(Place::Start(resolved.dir, resolved.new));
        };
        let resolved = if !elsewhere && self.same_device() {
            // The device's own way to its files, such as `/var` on macOS, may be a link, but only
            // above what the admin chose.
            let (way, listed) = above.split_at(self.way_to(path).min(above.len()));
            let way = way.iter();
            let way = way.fold(start.clone(), |path, name| paths::join(&path, name));
            place::resolve(&way, false, &self.budget)?.descend(listed)?
        } else {
            place::resolve(&start, private, &self.budget)?.descend(above)?
        };
        // At the original place the folders are whose they were.
        if resolved.exposed && elsewhere {
            self.expose();
        }
        if resolved.made && !private {
            self.tally
                .warn(path, Said::new(reason::MADE_ABOVE, MADE_ABOVE));
        }
        clear_leftovers(&resolved.dir);
        self.stack.push(Frame {
            path: parent(path).unwrap_or_default().to_owned(),
            dir: resolved.dir,
            entry: None,
            new: resolved.new,
            finish: Finish::Nothing,
            marked: false,
            taken: HashMap::new(),
        });
        Ok(Place::In((*name).to_owned()))
    }

    /// How many folders lie above what was chosen and `path` belongs to. When everything was, that
    /// is all of them: the server takes no list in which any other folder is missing.
    fn way_to(&self, path: &str) -> usize {
        let chosen = self.order.paths.iter();
        let chosen = chosen.filter(|chosen| *chosen == path || is_below(path, chosen));
        let ways = chosen.filter_map(|chosen| Some(place::split(chosen)?.1.len()));
        ways.min()
            .map_or(usize::MAX, |names| names.saturating_sub(1))
    }

    /// Where a path of the snapshot goes. Below a folder the whole path is kept, so nothing can
    /// meet: `C:/a` becomes `<folder>/C/a`, `//nas/share/a` becomes `<folder>/nas/share/a`.
    fn target(&self, path: &str) -> String {
        match &self.order.target {
            RestoreTarget::Folder { path: folder } => below(folder, self.order.platform, path),
            RestoreTarget::Original => path.to_owned(),
            RestoreTarget::Moved { to, .. } => match self.moved(path) {
                Some(names) => names
                    .into_iter()
                    .fold(to.clone(), |target, name| paths::join(&target, name)),
                None => path.to_owned(),
            },
        }
    }

    /// Whether `path` goes to a folder the admin chose, not to where it was.
    fn elsewhere(&self, path: &str) -> bool {
        match &self.order.target {
            RestoreTarget::Folder { .. } => true,
            RestoreTarget::Original => false,
            RestoreTarget::Moved { .. } => self.moved(path).is_some(),
        }
    }

    /// Notes that others may get at what goes into the chosen folder.
    fn expose(&mut self) {
        let chosen = match &self.order.target {
            RestoreTarget::Folder { path } => path,
            RestoreTarget::Moved { to, .. } => to,
            RestoreTarget::Original => return,
        };
        self.tally.exposed.get_or_insert_with(|| chosen.clone());
    }

    /// The names of `path` below the folder that is moved, when it is that folder or lies in it.
    fn moved<'a>(&self, path: &'a str) -> Option<Vec<&'a str>> {
        let RestoreTarget::Moved { from, .. } = &self.order.target else {
            return None;
        };
        let rest = rest_below(path, from, self.order.platform)?;
        Some(rest.split('/').filter(|name| !name.is_empty()).collect())
    }

    /// Another device also when it is this one: what is moved is not where its owner left it.
    fn same_device(&self) -> bool {
        self.order.same_device && !matches!(self.order.target, RestoreTarget::Moved { .. })
    }

    /// Fails for the second entry of the backup that goes to one place.
    fn claim(&mut self, path: &str) -> Result<(), Trouble> {
        let RestoreTarget::Moved { to, .. } = &self.order.target else {
            return Ok(());
        };
        let target = self.target(path);
        if rest_below(&target, to, self.order.platform).is_none() {
            return Ok(());
        }
        let place = match self.order.platform {
            Platform::Windows | Platform::Macos => fold_case(&target),
            Platform::Linux => target,
        };
        // Half of a hash stands for the path: a whole computer has millions.
        let mut key = [0; 16];
        key.copy_from_slice(&ChunkId::of(place.as_bytes()).as_bytes()[..16]);
        match self.met.insert(key) {
            true => Ok(()),
            false => Err(Trouble::Said(Said::new(
                reason::NAME_CLASH,
                "Not restored: the move puts another file of the backup in the same place.",
            ))),
        }
    }

    fn top(&mut self) -> Result<&mut Frame, Trouble> {
        let top = self.stack.last_mut();
        top.ok_or(Trouble::Place(PlaceError::NotFolder))
    }

    /// Whether a folder that is there gets the time and permissions from the backup. One that only
    /// lies on the way is not what the admin asked for.
    fn overwrites(&self, selection: Selection) -> bool {
        self.order.existing == Existing::Overwrite && selection == Selection::Chosen
    }

    /// What the marker in the folder of `entry` says: a hash, so that it names no path. Whoever gives
    /// a folder that was left another name, or has another backup restored over it, must not get it
    /// with the owner and permissions of that.
    fn purpose(&self, entry: &Entry) -> String {
        let target = self.target(&entry.path);
        let owner = entry.uid.map(|uid| uid.to_string()).unwrap_or_default();
        // No path has a zero in it.
        let purpose = format!(
            "hangar-backup/restore-marker/v1\0{}\0{}\0{target}\0{owner}",
            self.order.snapshot_id, entry.path
        );
        ChunkId::of(purpose.as_bytes()).to_string()
    }

    /// `finish` is for a folder that was there; one that this restore made gets everything.
    fn push(&mut self, entry: &Entry, dir: Dir, new: bool, finish: Finish) -> Result<(), Trouble> {
        let new = new && dir.is_fresh();
        let purpose = self.purpose(entry);
        let marked = if new {
            let mut marker = dir.create(MARKER)?;
            marker.write_all(purpose.as_bytes())?;
            // Empty after a power cut, it would no longer be known.
            marker.sync_all()?;
            true
        } else {
            // Left by an agent that was cut off in the middle of a file.
            clear_leftovers(&dir);
            // Only the agent's own word counts, not that of somebody who may write here.
            let marker = dir.look(MARKER)?;
            // On Windows an owner says little, what counts is who may write in the folder: they
            // could have put the marker there as well.
            let exposed = cfg!(windows) && dir.is_strange();
            let left = marker
                .is_some_and(|found| found.kind == Kind::File && found.stranger.is_none())
                && !exposed
                && dir.is_unfinished();
            let own = left && is_for(&dir, &purpose);
            // Otherwise the end of the folder says so, see [`Restorer::close`].
            if left && !own && finish != Finish::Everything {
                let said = Said::new(reason::ATTRIBUTES_NOT_SET, RIGHTS_LEFT);
                self.tally.warn(&entry.path, said);
            }
            own
        };
        self.stack.push(Frame {
            path: entry.path.clone(),
            dir,
            entry: Some(entry.clone()),
            new,
            finish: if marked { Finish::Everything } else { finish },
            marked,
            taken: HashMap::new(),
        });
        Ok(())
    }

    fn folder(&mut self, entry: &Entry, selection: Selection, name: &str) -> Result<(), Trouble> {
        let overwrites = self.overwrites(selection);
        let numbers_mean_the_same = self.same_device();
        let mut exposed = false;
        let top = self.top()?;
        let (new, finish) = match top.look(name)? {
            None => {
                top.dir.make(name)?;
                (true, Finish::Everything)
            }
            Some(found) if found.kind == Kind::Folder => {
                exposed = found
                    .stranger
                    .is_some_and(|uid| !numbers_mean_the_same || entry.uid != Some(uid))
                    || found.exposed;
                let same = found.modified_ns == entry.modified_ns;
                let finish = match overwrites {
                    true => Finish::Everything,
                    false if same => Finish::Time,
                    false => Finish::Nothing,
                };
                (false, finish)
            }
            Some(found) if found.kind == Kind::Link => return Err(PlaceError::Link.into()),
            Some(_) => return Err(PlaceError::NotFolder.into()),
        };
        let dir = top.dir.open(name)?;
        top.remember(name)?;
        if exposed && self.elsewhere(&entry.path) {
            self.expose();
        }
        self.push(entry, dir, new, finish)
    }

    /// The name the entry is written under: its own when it is free or may be taken, the name of
    /// a copy when both are to be kept. `None` when what is there stays and nothing is written.
    fn may_write(&mut self, entry: &Entry, name: &str) -> Result<Option<Slot>, Trouble> {
        let own = |fresh| Slot {
            name: name.to_owned(),
            copy: false,
            fresh,
        };
        let Some(found) = self.top()?.look(name)? else {
            return Ok(Some(own(true)));
        };
        match found.kind {
            Kind::Folder => Err(Trouble::Said(Said::new(
                reason::IN_THE_WAY,
                "Not restored: there is a folder of this name.",
            ))),
            Kind::Other => Err(Trouble::Said(Said::new(
                reason::IN_THE_WAY,
                "Not restored: there is something else of this name.",
            ))),
            Kind::File | Kind::Link => match self.order.existing {
                Existing::Overwrite => Ok(Some(own(false))),
                Existing::Keep => {
                    self.top()?.remember(name)?;
                    self.tally.kept += 1;
                    Ok(None)
                }
                Existing::KeepBoth => self.beside(entry, name, &found),
            },
        }
    }

    /// A name for the file from the backup beside the one that is there, `None` when that one is
    /// the same already.
    fn beside(
        &mut self,
        entry: &Entry,
        name: &str,
        found: &Found,
    ) -> Result<Option<Slot>, Trouble> {
        if is_same(entry, found) && self.leads_to_same(entry, name) {
            return Ok(self.same(name));
        }
        let suffix = self.order.copy_suffix.clone();
        let Some(suffix) = suffix.filter(|suffix| is_copy_suffix(suffix)) else {
            return Err(Trouble::Said(Said::new(
                reason::NAME_CLASH,
                "Not restored: the order has no name for a copy.",
            )));
        };
        for number in 1..=MAX_COPIES {
            let candidate = copy_name(name, &suffix, number);
            match place::find(&self.top()?.dir, &candidate) {
                Ok(None) => {
                    return Ok(Some(Slot {
                        name: candidate,
                        copy: true,
                        fresh: true,
                    }))
                }
                // Taken, whatever it is: a copy of an earlier restore is no proof of anything now.
                Ok(Some(_)) | Err(PlaceError::Short) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Trouble::Said(Said::new(
            reason::NAME_CLASH,
            "Not restored: there are too many copies of this name already.",
        )))
    }

    /// For a link of the same time: whether it leads where the one in the backup leads.
    fn leads_to_same(&mut self, entry: &Entry, name: &str) -> bool {
        let EntryKind::Symlink { target, .. } = &entry.kind else {
            return true;
        };
        let there = self
            .top()
            .ok()
            .and_then(|top| top.dir.link_target(name).ok());
        there.flatten().is_some_and(|there| there == *target)
    }

    /// What is there is what the backup has: it stays, and counts as left alone.
    fn same(&mut self, name: &str) -> Option<Slot> {
        // A name that cannot be remembered will meet its entry again anyway.
        if let Ok(top) = self.top() {
            let _ = top.remember(name);
        }
        self.tally.kept += 1;
        None
    }

    /// The first `own` of `chunks` are those of the file.
    fn file(
        &mut self,
        entry: &Entry,
        name: &str,
        own: usize,
        chunks: Range<usize>,
    ) -> Result<(), Trouble> {
        let small = own <= 1 && finish::takes(entry, name);
        // A name that one on the way may share is only looked at once that one is there.
        let on_the_way = !self.finishers.is_idle()
            && (!small
                || self.finishers.holds(name)
                || !matches!(place::find(&self.top()?.dir, name), Ok(None)));
        if on_the_way {
            self.settle().map_err(Trouble::End)?;
        }
        self.claim(&entry.path)?;
        let Some(slot) = self.may_write(entry, name)? else {
            return Ok(());
        };
        if small && slot.fresh && !slot.copy && self.finishers.ready() {
            return self.hand_over(entry, slot, chunks.start..chunks.start + own, chunks.end);
        }
        self.halted().map_err(Trouble::End)?;
        let mut file = self.top()?.dir.create(TEMPORARY)?;
        let filled = self.fill(&mut file, entry, &slot, own, chunks);
        if filled.is_err() {
            drop(file);
            let _ = self.top()?.dir.remove(TEMPORARY);
        }
        filled
    }

    fn fill(
        &mut self,
        file: &mut File,
        entry: &Entry,
        slot: &Slot,
        own: usize,
        chunks: Range<usize>,
    ) -> Result<(), Trouble> {
        let mut size = 0;
        for index in chunks.start..chunks.start + own {
            let bytes = self.chunk(index..chunks.end)?;
            file.write_all(&bytes)?;
            size += bytes.len() as u64;
            self.report().map_err(Trouble::End)?;
        }
        let handover = self.handover();
        let lacking = self.top()?.dir.finish_file(file, entry, handover)?;
        file.sync_all()?;
        self.put(TEMPORARY, slot)?;
        // The content is in its place now; what is still missing is worth a warning only.
        let attributes = self.top()?.dir.finish_placed(file, entry).is_ok();
        self.placed_file(&entry.path, size, lacking, attributes);
        Ok(())
    }

    /// The plain content of chunk `range.start`, see [`Fetcher::get`].
    fn chunk(&mut self, range: Range<usize>) -> Result<Bytes, Trouble> {
        match self.fetcher.get(range) {
            Ok(bytes) => Ok(bytes),
            Err(FetchError::Damaged) => {
                let text = "Not restored: its backup on the server is damaged.";
                Err(Trouble::Said(Said::new(reason::BACKUP_DAMAGED, text)))
            }
            Err(FetchError::Api(error)) => Err(Trouble::End(error.into())),
        }
    }

    fn placed_file(&mut self, path: &str, size: u64, lacking: Lacking, attributes: bool) {
        self.tally.files += 1;
        self.tally.bytes += size;
        self.tally.note(path, lacking);
        if !attributes {
            let text = "Restored, but its attributes could not be set.";
            let said = Said::new(reason::ATTRIBUTES_NOT_SET, text);
            self.tally.warn(path, said);
        }
    }

    /// Writes a small file that nothing is in the way of on one of the [`Finishers`]; what became
    /// of it is told by [`Restorer::settle`], or here when there are too many on the way.
    fn hand_over(
        &mut self,
        entry: &Entry,
        slot: Slot,
        own: Range<usize>,
        end: usize,
    ) -> Result<(), Trouble> {
        while self.finishers.is_full() {
            self.settle_one().map_err(Trouble::End)?;
        }
        let content = match own.is_empty() {
            true => Bytes::new(),
            false => self.chunk(own.start..end)?,
        };
        self.halted().map_err(Trouble::End)?;
        let temporary = self.finishers.temporary();
        let handover = self.handover();
        let control = self.control.clone();
        let overwrite = self.order.existing == Existing::Overwrite;
        let top = self.top()?;
        let file = top.dir.create(&temporary)?;
        let placer = match top.dir.placer(&temporary, &slot.name) {
            Ok(placer) => placer,
            Err(error) => {
                drop(file);
                let _ = top.dir.remove(&temporary);
                return Err(error.into());
            }
        };
        let job = Job {
            file,
            content,
            entry: entry.clone(),
            handover,
            placer,
            control,
            overwrite,
        };
        if let Err(error) = self.finishers.submit(job, temporary.clone(), slot.name) {
            let _ = self.top()?.dir.remove(&temporary);
            return Err(error.into());
        }
        Ok(())
    }

    /// Waits for every file on the way and counts it, in the order of the list. All of them, also
    /// after one that ends the restore.
    fn settle(&mut self) -> Result<(), End> {
        let mut end = Ok(());
        while !self.finishers.is_idle() {
            end = end.and(self.settle_one());
        }
        end
    }

    fn settle_one(&mut self) -> Result<(), End> {
        let Some(Pending {
            path,
            name,
            temporary,
            outcome,
        }) = self.finishers.next()
        else {
            return Ok(());
        };
        let size = outcome.size;
        let done = match outcome.what {
            Outcome::Placed {
                lacking,
                attributes,
            } => Ok((lacking, attributes)),
            // As for any other file.
            Outcome::Appeared {
                file,
                lacking,
                entry,
            } => {
                let slot = Slot {
                    name: name.clone(),
                    copy: false,
                    fresh: false,
                };
                // Replacing can wait for a program that holds the file, so this one is named.
                let waits = |file: String| {
                    let mut lane = self.lane.lock().unwrap_or_else(PoisonError::into_inner);
                    std::mem::replace(&mut *lane, file)
                };
                let before = waits(self.target(&path));
                let put = self.put(&temporary, &slot);
                *self.lane.lock().unwrap_or_else(PoisonError::into_inner) = before;
                let attributes = put.is_ok()
                    && (self.top().ok())
                        .is_some_and(|top| top.dir.finish_placed(&file, &entry).is_ok());
                if put.is_err() {
                    drop(file);
                    if let Ok(top) = self.top() {
                        let _ = top.dir.remove(&temporary);
                    }
                }
                put.map(|()| (lacking, attributes))
            }
            Outcome::Failed(error) => Err(Trouble::Place(error.into())),
            Outcome::Lost => {
                if let Ok(top) = self.top() {
                    let _ = top.dir.remove(&temporary);
                }
                let error = io::Error::other("the thread that wrote it has ended");
                Err(Trouble::Place(error.into()))
            }
            Outcome::Halted(reason) => Err(Trouble::End(ApiError::Halted(reason).into())),
        };
        match done {
            Ok((lacking, attributes)) => {
                // Only for the next name; this one is in its place, so it must not count as
                // failed.
                if let Ok(top) = self.top() {
                    let _ = top.remember(&name);
                }
                self.placed_file(&path, size, lacking, attributes);
            }
            Err(Trouble::End(end)) => return Err(end),
            Err(Trouble::Place(error)) if error.is_full() => return Err(End::DiskFull),
            Err(Trouble::Place(error)) => self.tally.fail(&path, placed(&error)),
            Err(Trouble::Said(said)) => self.tally.fail(&path, said),
        }
        self.report()
    }

    fn link(
        &mut self,
        entry: &Entry,
        name: &str,
        target: &str,
        folder: bool,
    ) -> Result<(), Trouble> {
        let windows = |platform| platform == Platform::Windows;
        if windows(self.order.platform) != windows(platform()) {
            let text = "Not restored: a link from another platform leads nowhere here.";
            return Err(Trouble::Said(Said::new(reason::LINK_OTHER_PLATFORM, text)));
        }
        self.claim(&entry.path)?;
        let Some(slot) = self.may_write(entry, name)? else {
            return Ok(());
        };
        let handover = self.handover();
        let top = self.top()?;
        top.dir.link(TEMPORARY, target, folder)?;
        let finished = top.dir.finish_link(TEMPORARY, entry, handover);
        if let Err(trouble) = self.put(TEMPORARY, &slot) {
            let _ = self.top()?.dir.remove(TEMPORARY);
            return Err(trouble);
        }
        self.tally.files += 1;
        match finished {
            Ok(lacking) => self.tally.note(&entry.path, lacking),
            Err(_) => {
                let text = "Restored, but its owner or time could not be set.";
                let said = Said::new(reason::ATTRIBUTES_NOT_SET, text);
                self.tally.warn(&entry.path, said);
            }
        }
        Ok(())
    }

    /// Moves what was written under `from` to its name.
    fn put(&mut self, from: &str, slot: &Slot) -> Result<(), Trouble> {
        self.halted().map_err(Trouble::End)?;
        let existing = self.order.existing;
        #[cfg(windows)]
        let control = self.control.clone();
        let top = self.top()?;
        match existing {
            // On a share nothing ends the wait for a file that a program holds, and a rename that
            // waits there still happens once it is free, though the order may be withdrawn by then.
            // So the wait comes first and the question is asked again before the rename. A file that
            // becomes held between the two can still be replaced late: at most that one.
            #[cfg(windows)]
            Existing::Overwrite => {
                top.dir
                    .replace_once_free(from, &slot.name, || match control.halted() {
                        Some(reason) => Err(Trouble::End(ApiError::Halted(reason).into())),
                        None => Ok(()),
                    })?;
            }
            #[cfg(not(windows))]
            Existing::Overwrite => top.dir.replace(from, &slot.name)?,
            // Fails when something has come to the name since it was looked at.
            Existing::Keep | Existing::KeepBoth => top.dir.place(from, &slot.name)?,
        }
        // Only for the next name; this one is in its place, so it must not count as failed. A
        // copy is not what any entry of the list means, so no entry may take it for one.
        if !slot.copy {
            let _ = top.remember(&slot.name);
        }
        Ok(())
    }

    /// Owners are numbers, which mean the same people only on the device they are from. The
    /// original place of another device is for moving to a new computer, where they are wanted all
    /// the same; in any other folder a stranger would get the files.
    fn handover(&self) -> Handover {
        let folder = matches!(self.order.target, RestoreTarget::Folder { .. });
        Handover {
            owner: !folder || self.same_device(),
            special: !folder && self.same_device(),
        }
    }

    fn close(&mut self, frame: Frame) {
        if frame.marked {
            let _ = frame.dir.remove(MARKER);
        }
        if let Some(entry) = frame.entry {
            let finished = match frame.finish {
                Finish::Nothing => Ok(Lacking::default()),
                Finish::Time => frame.dir.finish_time(&entry).map(|()| Lacking::default()),
                Finish::Everything => frame.dir.finish(&entry, self.handover(), frame.marked),
            };
            match finished {
                Ok(lacking) if lacking.rights => {
                    let said = Said::new(reason::ATTRIBUTES_NOT_SET, RIGHTS_LEFT);
                    self.tally.warn(&entry.path, said);
                }
                Ok(lacking) => self.tally.note(&entry.path, lacking),
                Err(_) => {
                    let text = "The folder's time or permissions could not be set.";
                    let said = Said::new(reason::ATTRIBUTES_NOT_SET, text);
                    self.tally.warn(&entry.path, said);
                }
            }
        }
        frame.dir.sync();
    }
}

/// Whether the marker in `dir` says `purpose`. That of an agent before 0.2.0 is empty.
fn is_for(dir: &Dir, purpose: &str) -> bool {
    let read = || {
        let mut text = Vec::new();
        let marker = dir.open_file(MARKER)?;
        marker
            .take(purpose.len() as u64 + 1)
            .read_to_end(&mut text)?;
        Ok::<_, io::Error>(text)
    };
    read().is_ok_and(|text| text == purpose.as_bytes())
}

/// Where a restore below `folder` puts `path` of a snapshot from `platform`.
pub(crate) fn below(folder: &str, platform: Platform, path: &str) -> String {
    let has_drive = platform == Platform::Windows && !path.starts_with('/');
    let names = path.split('/').filter(|name| !name.is_empty());
    names
        .enumerate()
        .fold(folder.to_owned(), |target, (index, name)| {
            let drive = has_drive && index == 0;
            paths::join(&target, if drive { &name[..1] } else { name })
        })
}

/// A name every restore needs for itself.
pub fn is_own_name(name: &str) -> bool {
    if place::is_guard(name) {
        return true;
    }
    [TEMPORARY, MARKER]
        .iter()
        .any(|own| own.eq_ignore_ascii_case(name))
        || finish::is_temporary(name)
}

/// Removes what a restore that was cut off left half written in a folder.
fn clear_leftovers(dir: &Dir) {
    let _ = dir.remove(TEMPORARY);
    for name in finish::temporaries() {
        let _ = dir.remove(&name);
    }
}

/// The folder a path lies in; none for the root, a drive or a share.
fn parent(path: &str) -> Option<&str> {
    if let Some(share) = path.strip_prefix("//") {
        let cut = share.rfind('/')?;
        // `//nas/share` is where its paths start.
        return share[..cut].contains('/').then(|| &path[..cut + 2]);
    }
    match path.rfind('/')? {
        0 if path.len() == 1 => None,
        0 => Some("/"),
        cut => Some(&path[..cut]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_knows_its_folder_up_to_where_it_starts() {
        for (path, folder) in [
            ("/", None),
            ("/a", Some("/")),
            ("/a/b", Some("/a")),
            ("C:", None),
            ("C:/a", Some("C:")),
            ("//nas/share", None),
            ("//nas/share/a", Some("//nas/share")),
            ("//nas", None),
        ] {
            assert_eq!(parent(path), folder, "{path}");
        }
    }
}
