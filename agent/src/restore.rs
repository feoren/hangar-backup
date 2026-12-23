//! One restore: reads the part of the file list the order names, page by page, and writes it.
//!
//! The file list is untrusted: it may come from another device. It has to be sorted, names nothing
//! twice and nothing that was not asked for, and everything in a folder follows that folder.
//! Because every folder on the way is held open ([`crate::place`]), no link is followed under a
//! name from the list, whether it comes from there or lies there already.
//!
//! A file gets its name only once it is complete: it is written beside its place and moved there.
//! A folder gets its time and permissions when everything in it is done. Until then a marker in it
//! says that a restore made it, for the case that the agent is cut off and goes on later, be it with
//! this order or a new one.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write as _};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::{
    select, CommandResult, Existing, Platform, RestoreCount, RestoreOrder, RestoreTarget, Selection,
};
use hangar_backup_protocol::copy::{copy_name, is_copy_suffix, MAX_COPIES};
use hangar_backup_protocol::{
    compare_paths, is_below, ChunkRef, Entry, EntryKind, Warning, MAX_WARNINGS,
};
use tokio::runtime::Handle;

use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::device::platform;
use crate::fetch::{FetchError, Fetcher};
use crate::paths;
use crate::place::{self, Dir, Found, Handover, Key, Kind, Lacking, PlaceError};

/// What is being written, until it gets its name. The same for every order, so the next one clears
/// away what an earlier one left. An agent works on one restore at a time.
const TEMPORARY: &str = ".hangar-backup-restore.tmp";
/// In a folder a restore made and has not finished.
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

/// Why one entry was not restored, or the whole restore ends.
enum Trouble {
    Place(PlaceError),
    Text(&'static str),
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

/// Runs an order to its end. `Ok(None)` when there is nobody to tell: the order was withdrawn, or
/// the agent stops and gets the order again when it is back.
pub async fn execute(
    api: &Api,
    command: i64,
    order: RestoreOrder,
    control: Arc<Control>,
    places: place::Places,
) -> Result<Option<CommandResult>, ApiError> {
    let failed = |message: &str| {
        Ok(Some(CommandResult::Failed {
            message: message.to_owned(),
            warnings: Vec::new(),
        }))
    };
    match &order.target {
        RestoreTarget::Original if order.platform != platform() => {
            return failed("The files are from another platform and have no original place here.");
        }
        RestoreTarget::Folder { path } if place::split(path).is_none() => {
            return failed("The folder is not a path of this device.");
        }
        RestoreTarget::Original | RestoreTarget::Folder { .. } => {}
    }
    let handle = Handle::current();
    let fetcher = Fetcher::new(api.clone(), control.clone(), handle.clone(), command);
    let source = Source {
        api: api.clone(),
        control,
        handle,
        command,
    };
    let writer = tokio::task::spawn_blocking(move || {
        let budget = place::Budget::keeping_out(&places);
        let mut restorer = Restorer::new(order, fetcher, source.clone(), budget);
        let end = restorer.run(&source);
        (end, restorer.tally)
    });
    let Ok((end, mut tally)) = writer.await else {
        return failed("The thread that writes the files failed.");
    };
    match end {
        Ok(()) => Ok(Some(tally.result())),
        Err(End::Api(ApiError::Halted(_))) => Ok(None),
        // Withdrawn or answered: the server does not wait for anything.
        Err(End::Api(error)) if error.status() == Some(409) => Ok(None),
        // The server speaks another version now. The order waits until the two fit again.
        Err(End::Api(ApiError::Protocol)) => Ok(None),
        Err(End::Api(error @ ApiError::Removed)) => Err(error),
        Err(end) => Ok(Some(CommandResult::Failed {
            message: format!(
                "Ended early: {end}. {} files were restored before.",
                tally.files
            ),
            warnings: tally.all_warnings(),
        })),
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
struct Tally {
    files: u64,
    bytes: u64,
    kept: u64,
    failed: u64,
    warnings: Vec<Warning>,
    owners: Note,
    specials: Note,
    exposed: Note,
}

/// A folder that was there before the restore: on Windows one that is open to whoever signs in,
/// which a folder of one account is not; on Unix one of another user.
const EXPOSED: &str = if cfg!(windows) {
    "The folder was there and everyone who can sign in to this computer may open it, so they can read what was restored into it. Restore into a folder of your own, or restrict who may open this one."
} else {
    "The folder was there and belongs to another user, who can change what is in it."
};

impl Note {
    fn add(&mut self, path: &str) {
        if self.count == 0 {
            path.clone_into(&mut self.first);
        }
        self.count += 1;
    }
}

impl Tally {
    fn warn(&mut self, path: &str, message: impl Into<String>) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(Warning {
                path: path.to_owned(),
                message: message.into(),
            });
        }
    }

    fn fail(&mut self, path: &str, message: impl Into<String>) {
        self.failed += 1;
        self.warn(path, message);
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
                "The owner is not the one it had: the agent may not set it, or the files are from another device.",
            ),
            (
                std::mem::take(&mut self.specials),
                "The permission to run as its owner or group was left out for safety.",
            ),
            (std::mem::take(&mut self.exposed), EXPOSED),
        ];
        // They stand for many, so they must not fall off the end.
        self.warnings.truncate(MAX_WARNINGS - notes.len());
        for (note, text) in notes {
            if note.count > 0 {
                let text = format!("{text} Entries like this: {}.", note.count);
                self.warn(&note.first, text);
            }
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
            Some(_) => Err(Trouble::Text(
                "Not restored: to this system it has the same name as another entry.",
            )),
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
}

/// Whether what lies there is the file or link that the backup has: the same size, for a file,
/// and the same time. The content is not read: a file that was changed and given its old size and
/// time again counts as the same. Nothing needs to be written for it.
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

/// Tells the server how far the restore is, now and then.
struct Reporter {
    source: Source,
    every: Duration,
    last: Instant,
    /// Not any more once the server has no route for it: an older one.
    active: bool,
}

struct Restorer {
    order: RestoreOrder,
    reporter: Reporter,
    fetcher: Fetcher,
    tally: Tally,
    stack: Vec<Frame>,
    /// Chosen paths the list has not named yet.
    missing: HashSet<String>,
    /// The last entry, and whether it was a folder.
    last: Option<(String, bool)>,
    /// A folder that could not be opened: nothing below it can be restored. With what each entry
    /// below is told, if anything.
    blocked: Option<(String, Option<String>)>,
    /// A page was damaged, so folders may be missing from the list.
    gap: bool,
    /// What waiting for files that other programs hold has cost so far.
    budget: place::Budget,
}

impl Restorer {
    fn new(order: RestoreOrder, fetcher: Fetcher, source: Source, budget: place::Budget) -> Self {
        Self {
            missing: order.paths.iter().cloned().collect(),
            order,
            reporter: Reporter {
                every: source.api.timing().progress_interval,
                source,
                last: Instant::now(),
                active: true,
            },
            fetcher,
            tally: Tally::default(),
            stack: Vec::new(),
            last: None,
            blocked: None,
            gap: false,
            budget,
        }
    }

    fn run(&mut self, source: &Source) -> Result<(), End> {
        let end = self.pages(source);
        // Also after an early end: the folders made so far get what belongs to them. But when the
        // order comes again, they stay marked and open for what is still missing in them.
        let comes_again = matches!(end, Err(End::Api(ApiError::Halted(_) | ApiError::Protocol)));
        while let Some(frame) = self.stack.pop() {
            if !(comes_again && frame.marked) {
                self.close(frame);
            }
        }
        end?;
        let mut missing: Vec<String> = self.missing.drain().collect();
        missing.sort_unstable();
        for path in missing {
            let text = match self.gap {
                true => "Not found, but a part of the file list is damaged.",
                false => "The backup does not have this.",
            };
            self.tally.fail(&path, text);
        }
        Ok(())
    }

    /// Says how far the restore is when it is time to. The server answers 409 when the order is
    /// withdrawn, which ends the restore here and now instead of with the next chunk.
    fn report(&mut self) -> Result<(), End> {
        if !self.reporter.active || self.reporter.last.elapsed() < self.reporter.every {
            return Ok(());
        }
        self.reporter.last = Instant::now();
        let Source {
            api,
            control,
            handle,
            command,
        } = &self.reporter.source;
        let sent = handle.block_on(api.restore_progress(*command, &self.tally.count(), control));
        match sent {
            Ok(()) => Ok(()),
            Err(error @ ApiError::Halted(_)) => Err(error.into()),
            Err(error) if error.status() == Some(409) => Err(error.into()),
            // A server without the route; the progress is a courtesy.
            Err(error) if matches!(error.status(), Some(404 | 405)) => {
                self.reporter.active = false;
                Ok(())
            }
            Err(_) => Ok(()),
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
                    self.gap = true;
                    let text = "A part of the file list is damaged; files are missing without being named.";
                    self.tally.fail("", text);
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
                match told {
                    Some(told) => self.tally.fail(&entry.path, told),
                    None => self.tally.failed += 1,
                }
                continue;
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
    fn blocked_by(&mut self, path: &str) -> Option<Option<String>> {
        let blocked = self.blocked.as_ref();
        let told = blocked
            .filter(|(folder, _)| is_below(path, folder))
            .map(|(_, told)| told.clone());
        if told.is_none() {
            self.blocked = None;
        }
        told
    }

    /// `chunks` starts with those of the entry and ends where the next ones may not be needed.
    fn restore(
        &mut self,
        entry: &Entry,
        selection: Selection,
        chunks: Range<usize>,
    ) -> Result<(), End> {
        let Err(trouble) = self.write(entry, selection, chunks) else {
            return self.report();
        };
        // Each entry below is told as well, not only the folder.
        let own = matches!(&trouble, Trouble::Place(error) if error.is_own());
        let message = match trouble {
            Trouble::End(end) => return Err(end),
            Trouble::Place(error) if error.is_full() => return Err(End::DiskFull),
            Trouble::Place(error) => format!("Not restored: {error}."),
            Trouble::Text(text) => text.to_owned(),
        };
        self.tally.fail(&entry.path, message.clone());
        if entry.kind == EntryKind::Directory {
            self.blocked = Some((entry.path.clone(), own.then_some(message)));
        }
        self.report()
    }

    fn write(
        &mut self,
        entry: &Entry,
        selection: Selection,
        chunks: Range<usize>,
    ) -> Result<(), Trouble> {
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
        if let (Some(top), Some(parent)) = (self.stack.last(), parent(path)) {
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
        let (start, names) = match &self.order.target {
            // Only the chosen folder is the admin's word, the rest is from the list.
            RestoreTarget::Folder { path } => {
                let names = target[path.len()..].split('/');
                (path, names.filter(|name| !name.is_empty()).collect())
            }
            RestoreTarget::Original => {
                let (start, names) = place::split(&target).ok_or(PlaceError::Name)?;
                (&start.to_owned(), names)
            }
        };
        let original = self.order.target == RestoreTarget::Original;
        let Some((name, above)) = names.split_last() else {
            // A drive, or the folder that was chosen as the target.
            let resolved = place::resolve(start, !original, &self.budget)?;
            if resolved.exposed && !original {
                self.tally.exposed.add(path);
            }
            return Ok(Place::Start(resolved.dir, resolved.new));
        };
        let resolved = if original && self.order.same_device {
            // The device's own way to its files, such as `/var` on macOS, may be a link, but only
            // above what the admin chose.
            let (way, listed) = above.split_at(self.way_to(path).min(above.len()));
            let way = way.iter();
            let way = way.fold(start.clone(), |path, name| paths::join(&path, name));
            place::resolve(&way, false, &self.budget)?.descend(listed)?
        } else {
            place::resolve(start, !original, &self.budget)?.descend(above)?
        };
        // At the original place the folders are whose they were.
        if resolved.exposed && !original {
            self.tally.exposed.add(path);
        }
        if resolved.made && original {
            let text = match cfg!(windows) {
                true => "A folder above this was missing. It was made with the permissions of the one it is in; check them.",
                false => "A folder above this was missing. It was made for the agent's user only; check its permissions.",
            };
            self.tally.warn(path, text);
        }
        let _ = resolved.dir.remove(TEMPORARY);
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
        let RestoreTarget::Folder { path: folder } = &self.order.target else {
            return path.to_owned();
        };
        let has_drive = self.order.platform == Platform::Windows && !path.starts_with('/');
        let names = path.split('/').filter(|name| !name.is_empty());
        names
            .enumerate()
            .fold(folder.clone(), |target, (index, name)| {
                let drive = has_drive && index == 0;
                paths::join(&target, if drive { &name[..1] } else { name })
            })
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

    /// `finish` is for a folder that was there; one that this restore made gets everything.
    fn push(&mut self, entry: &Entry, dir: Dir, new: bool, finish: Finish) -> Result<(), Trouble> {
        let marked = if new {
            dir.create(MARKER)?;
            true
        } else {
            // Left by an agent that was cut off in the middle of a file.
            let _ = dir.remove(TEMPORARY);
            // Only the agent's own word counts, not that of somebody who may write here.
            let marker = dir.look(MARKER)?;
            // On Windows an owner says little, what counts is who may write in the folder: they
            // could have put the marker there as well.
            let exposed = cfg!(windows) && dir.is_strange();
            marker.is_some_and(|found| found.kind == Kind::File && found.stranger.is_none())
                && !exposed
                && dir.is_unfinished()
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
        let numbers_mean_the_same = self.order.same_device;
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
        if exposed {
            self.tally.exposed.add(&entry.path);
        }
        self.push(entry, dir, new, finish)
    }

    /// The name the entry is written under: its own when it is free or may be taken, the name of
    /// a copy when both are to be kept. `None` when what is there stays and nothing is written.
    fn may_write(&mut self, entry: &Entry, name: &str) -> Result<Option<Slot>, Trouble> {
        let own = || Slot {
            name: name.to_owned(),
            copy: false,
        };
        let Some(found) = self.top()?.look(name)? else {
            return Ok(Some(own()));
        };
        match found.kind {
            Kind::Folder => Err(Trouble::Text(
                "Not restored: there is a folder of this name.",
            )),
            Kind::Other => Err(Trouble::Text(
                "Not restored: there is something else of this name.",
            )),
            Kind::File | Kind::Link => match self.order.existing {
                Existing::Overwrite => Ok(Some(own())),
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
            return Err(Trouble::Text(
                "Not restored: the order has no name for a copy.",
            ));
        };
        for number in 1..=MAX_COPIES {
            let candidate = copy_name(name, &suffix, number);
            match place::find(&self.top()?.dir, &candidate) {
                Ok(None) => {
                    return Ok(Some(Slot {
                        name: candidate,
                        copy: true,
                    }))
                }
                // Taken, whatever it is: a copy of an earlier restore is no proof of anything now.
                Ok(Some(_)) | Err(PlaceError::Short) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Trouble::Text(
            "Not restored: there are too many copies of this name already.",
        ))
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
        let Some(slot) = self.may_write(entry, name)? else {
            return Ok(());
        };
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
            let bytes = match self.fetcher.get(index..chunks.end) {
                Ok(bytes) => bytes,
                Err(FetchError::Damaged) => {
                    let text = "Not restored: its backup on the server is damaged.";
                    return Err(Trouble::Text(text));
                }
                Err(FetchError::Api(error)) => return Err(Trouble::End(error.into())),
            };
            file.write_all(&bytes)?;
            size += bytes.len() as u64;
            self.report().map_err(Trouble::End)?;
        }
        let handover = self.handover();
        let lacking = self.top()?.dir.finish_file(file, entry, handover)?;
        file.sync_all()?;
        self.put(slot)?;
        self.tally.files += 1;
        self.tally.bytes += size;
        self.tally.note(&entry.path, lacking);
        // The content is in its place now; what is still missing is worth a warning only.
        if self.top()?.dir.finish_placed(file, entry).is_err() {
            let text = "Restored, but its attributes could not be set.";
            self.tally.warn(&entry.path, text);
        }
        Ok(())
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
            return Err(Trouble::Text(text));
        }
        let Some(slot) = self.may_write(entry, name)? else {
            return Ok(());
        };
        let handover = self.handover();
        let top = self.top()?;
        top.dir.link(TEMPORARY, target, folder)?;
        let finished = top.dir.finish_link(TEMPORARY, entry, handover);
        if let Err(trouble) = self.put(&slot) {
            let _ = self.top()?.dir.remove(TEMPORARY);
            return Err(trouble);
        }
        self.tally.files += 1;
        match finished {
            Ok(lacking) => self.tally.note(&entry.path, lacking),
            Err(_) => {
                let text = "Restored, but its owner or time could not be set.";
                self.tally.warn(&entry.path, text);
            }
        }
        Ok(())
    }

    /// Moves what was written to its name.
    fn put(&mut self, slot: &Slot) -> Result<(), Trouble> {
        let existing = self.order.existing;
        let top = self.top()?;
        match existing {
            Existing::Overwrite => top.dir.replace(TEMPORARY, &slot.name)?,
            // Fails when something has come to the name since it was looked at.
            Existing::Keep | Existing::KeepBoth => top.dir.place(TEMPORARY, &slot.name)?,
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
        let original = self.order.target == RestoreTarget::Original;
        Handover {
            owner: original || self.order.same_device,
            special: original && self.order.same_device,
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
                Finish::Everything => frame.dir.finish(&entry, self.handover()),
            };
            match finished {
                Ok(lacking) => self.tally.note(&entry.path, lacking),
                Err(_) => {
                    let text = "The folder's time or permissions could not be set.";
                    self.tally.warn(&entry.path, text);
                }
            }
        }
        frame.dir.sync();
    }
}

/// A name every restore needs for itself.
pub fn is_own_name(name: &str) -> bool {
    if place::is_guard(name) {
        return true;
    }
    [TEMPORARY, MARKER]
        .iter()
        .any(|own| own.eq_ignore_ascii_case(name))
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
