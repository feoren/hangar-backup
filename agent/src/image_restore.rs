//! Writes the image of a snapshot back to a file, then reads every block again and compares it with
//! the list. Only a target the admin named, only a file, only one that is large enough, and never
//! one that an image is being read from. Success is reported only for a target that matches the
//! list block for block.
//!
//! The image is written beside its place, as a file only the agent's user can read, and moved there
//! once it has been checked, so there is never a half-written file under the name the admin chose
//! and what was there stays whole until then. A larger file keeps what lies behind the image. The
//! folder is held open and every name is used inside it, so no link put there meanwhile leads
//! elsewhere.
//!
//! A device named by its path is refused. A whole disk is written only when the order names it by
//! its identity: [`crate::disks`] then finds and locks it, and [`crate::disks::write`] writes and
//! checks it, without a file beside it.
//!
//! The parts of an image are written one after the other from the start of the target. Where each
//! one belongs on a disk is for the slice that keeps the partition table.

use crate::disks::notes::Notes;
use crate::shared::Said;
use hangar_backup_protocol::reason;
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use hangar_backup_protocol::agent::{CommandResult, ImageRestoreOrder, RestoreCount};
use hangar_backup_protocol::disk::DiskId;
use hangar_backup_protocol::image::{
    total_blocks, total_bytes, validate_image_path, Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES,
};
use tokio::runtime::Handle;

use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::disks::write::{self, Pages, WriteError};
use crate::disks::{self, DiskError};
use crate::fetch::{FetchError, Fetcher};
use crate::image::{is_being_read, is_device_path, locate};
use crate::place::{self, Dir, Key, Kind, PlaceError};

/// The file an image is written to before it gets its name.
const TEMPORARY_END: &str = ".hangar-backup-image.tmp";
/// How often the server is told how far the restore is.
const REPORT_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
enum TargetError {
    #[error("an image is being read from the target right now")]
    Active,
    #[error("the target is not named by an absolute path")]
    Relative,
    #[error("the target is there already, and the order does not allow writing over it")]
    Exists,
    #[error("the target is no file")]
    Kind,
    #[error("a device cannot be a target yet, only a file")]
    Device,
    #[error("the target is a link, which is not followed")]
    Link,
    #[error("the target was changed by somebody else while the image was written")]
    Changed,
    #[error("the folder of the target cannot be used: {0}")]
    Place(PlaceError),
    #[error("the target holds {have} bytes and the image needs {need}")]
    TooSmall { have: u64, need: u64 },
    #[error("the target cannot be opened: {0}")]
    Open(io::Error),
}

/// Why a restore ends before the image is back and checked.
#[derive(Debug, thiserror::Error)]
enum End {
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("{0}")]
    Target(#[from] TargetError),
    #[error("the block list of the backup is not in order")]
    List,
    #[error("a part of the backup is damaged")]
    Damaged,
    #[error("the target cannot be written at byte {at}: {error}")]
    Write { at: u64, error: io::Error },
    #[error("the target cannot be read back at byte {at}: {error}")]
    ReadBack { at: u64, error: io::Error },
    #[error("the target does not hold what the backup does: block {block} differs")]
    Differs { block: u64 },
    #[error("{0}")]
    Disk(#[from] DiskError),
    #[error("the disk holds {have} bytes and the image needs {need}")]
    TooSmall { have: u64, need: u64 },
    #[error("the disk has sectors of another size than the disk of the image")]
    Sector,
    #[error("{0}")]
    Writing(WriteError),
}

impl From<WriteError> for End {
    fn from(error: WriteError) -> Self {
        match error {
            WriteError::Fetch(error) => error.into(),
            WriteError::List => Self::List,
            WriteError::Stopped(error) => Self::Api(error),
            WriteError::Write { at, error } => Self::Write { at, error },
            WriteError::ReadBack { at, error } => Self::ReadBack { at, error },
            WriteError::Differs { block } => Self::Differs { block },
            WriteError::TooSmall { have, need } => Self::TooSmall { have, need },
            WriteError::Sector { .. } => Self::Sector,
            other => Self::Writing(other),
        }
    }
}

impl From<FetchError> for End {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Damaged => Self::Damaged,
            FetchError::Api(error) => Self::Api(error),
        }
    }
}

/// Runs an order to its end. `Ok(None)` when there is nobody to tell: the order was withdrawn, or
/// the agent stops and gets the order again when it is back.
pub async fn execute(
    api: &Api,
    command: i64,
    order: ImageRestoreOrder,
    control: Arc<Control>,
    places: place::Places,
    notes: Notes,
) -> Result<Option<CommandResult>, ApiError> {
    let source = Source {
        api: api.clone(),
        control,
        handle: Handle::current(),
        command,
    };
    let writer = tokio::task::spawn_blocking(move || {
        let budget = place::Budget::keeping_out(&places);
        match order.disk {
            // Never the path alone: it may name another disk than the one that was chosen.
            Some(ref id) => write_disk(&order, id, source, &notes),
            None => Restorer::new(&order, source, budget).run(),
        }
    });
    let Ok(end) = writer.await else {
        let text = "The thread that writes the image failed.";
        return Ok(Some(Said::about(reason::AGENT_FAILED, text, text).failed()));
    };
    match end {
        Ok(done) => Ok(Some(CommandResult::Restored {
            files: done.parts,
            bytes: done.bytes,
            kept: 0,
            failed: 0,
            warnings: Vec::new(),
        })),
        Err(End::Api(ApiError::Halted(_))) => Ok(None),
        // Withdrawn or answered: the server does not wait for anything.
        Err(End::Api(error)) if error.status() == Some(409) => Ok(None),
        // The server speaks another version now. The order waits until the two fit again.
        Err(End::Api(ApiError::Protocol)) => Ok(None),
        Err(End::Api(error @ ApiError::Removed)) => Err(error),
        Err(end) => Ok(Some(not_restored(&end).failed())),
    }
}

fn not_restored(end: &End) -> Said {
    let text = format!("The image was not restored: {end}.");
    match end {
        End::Differs { block } => {
            Said::about(reason::IMAGE_DIFFERS, format!("block {block}"), text)
        }
        End::Damaged | End::List => Said::new(reason::BACKUP_DAMAGED, text),
        End::Api(error) => {
            let code = match error.is_break() {
                true => reason::SERVER_UNREACHABLE,
                false => reason::ENDED_EARLY,
            };
            Said::about(code, end.to_string(), text)
        }
        End::Write { error, .. } | End::Target(TargetError::Open(error)) if place::full(error) => {
            Said::new(reason::DISK_FULL, text)
        }
        End::Target(TargetError::Place(error)) if error.is_full() => {
            Said::new(reason::DISK_FULL, text)
        }
        End::Disk(error) => error.said(text),
        End::TooSmall { .. } => Said::new(reason::DISK_TOO_SMALL, text),
        End::Sector => Said::new(reason::DISK_SECTOR, text),
        _ => Said::about(reason::IMAGE_TARGET, end.to_string(), text),
    }
}

/// The block list on the server.
struct Source {
    api: Api,
    control: Arc<Control>,
    handle: Handle,
    command: i64,
}

struct Done {
    parts: u64,
    bytes: u64,
}

/// The pages and chunks of an order, as the writer of disks asks for them.
struct Downloads {
    source: Source,
    fetcher: Fetcher,
    /// The page the fetcher is at, and the next chunk of it that comes without starting over.
    at: Option<(u32, usize)>,
}

impl Pages for Downloads {
    fn page(&mut self, number: u32) -> Result<ImagePage, FetchError> {
        let Source {
            api,
            control,
            handle,
            command,
        } = &self.source;
        let asked = handle.block_on(api.restore_image_page(*command, number, control));
        Ok(asked?)
    }

    fn chunk(&mut self, page: &ImagePage, index: usize) -> Result<Bytes, FetchError> {
        let refs = page.chunk_refs();
        let count = refs.len();
        let forwards = self
            .at
            .is_some_and(|(at, next)| at == page.page && index >= next);
        if !forwards {
            self.fetcher.turn_to(page.page, refs);
        }
        self.at = Some((page.page, index + 1));
        self.fetcher.get(index..count)
    }
}

/// Writes the image onto the disk the admin chose by its identity.
fn write_disk(
    order: &ImageRestoreOrder,
    id: &DiskId,
    source: Source,
    notes: &Notes,
) -> Result<Done, End> {
    if !order.overwrite {
        return Err(TargetError::Exists.into());
    }
    // Found, checked and locked before anything else is asked.
    let mut disk = disks::open_target(id, &[])?;
    notes.accept(source.command, disk.as_mut())?;
    let fetcher = Fetcher::new(
        source.api.clone(),
        source.control.clone(),
        source.handle.clone(),
        source.command,
    );
    let mut pages = Downloads {
        source,
        fetcher,
        at: None,
    };
    let plan = write::prepare(&mut pages, disk.len(), disk.sector())?;
    let Source {
        api,
        control,
        handle,
        command,
    } = &pages.source;
    let (api, control, handle, command) = (api.clone(), control.clone(), handle.clone(), *command);
    let mut reporter = Reporter::new(api, control, handle, command);
    write::write(&mut pages, disk.as_mut(), &plan, 0, &mut |step| {
        reporter.report(step.bytes)
    })?;
    Ok(Done {
        parts: 1,
        bytes: plan.bytes,
    })
}

/// Tells the server how far a restore is, now and then. An answer of 409 ends the restore.
struct Reporter {
    api: Api,
    control: Arc<Control>,
    handle: Handle,
    command: i64,
    last: Instant,
    reporting: bool,
}

impl Reporter {
    fn new(api: Api, control: Arc<Control>, handle: Handle, command: i64) -> Self {
        Self {
            api,
            control,
            handle,
            command,
            last: Instant::now(),
            reporting: true,
        }
    }

    /// Also the place where a restore that is to stop is stopped.
    fn report(&mut self, bytes: u64) -> Result<(), ApiError> {
        if let Some(reason) = self.control.halted() {
            return Err(ApiError::Halted(reason));
        }
        if !self.reporting || self.last.elapsed() < REPORT_EVERY {
            return Ok(());
        }
        self.last = Instant::now();
        let count = RestoreCount {
            files: 0,
            bytes,
            kept: 0,
            failed: 0,
        };
        let told = self
            .api
            .restore_progress(self.command, &count, &self.control);
        match self.handle.block_on(told) {
            Ok(()) => Ok(()),
            Err(error @ ApiError::Halted(_)) => Err(error),
            Err(error) if error.status() == Some(409) => Err(error),
            // A server without the route; the progress is a courtesy.
            Err(error) if matches!(error.status(), Some(404 | 405)) => {
                self.reporting = false;
                Ok(())
            }
            Err(_) => Ok(()),
        }
    }
}

/// The target of an image: a file, written beside its place as a file of its own and moved there
/// once it has been checked. What is there under the name stays whole until that moment.
struct Target {
    /// The folder, held open: everything below is done by a name in it.
    dir: Dir,
    name: String,
    temporary: String,
    file: File,
    /// Set when the order writes over a file: what it was, to see that it is still the same file
    /// when the new one takes its place.
    replaces: Option<Replaced>,
}

struct Replaced {
    key: Key,
    /// Opened before anything was written, for what lies behind the image.
    old: File,
    len: u64,
}

impl Target {
    /// Only a file: a device would be written without anyone having locked it, asked the system
    /// whether it is mounted or in use, or checked that it is not the disk the system runs from.
    /// That is left for a slice that does.
    fn prepare(
        path: &str,
        overwrite: bool,
        need: u64,
        budget: &place::Budget,
    ) -> Result<Self, TargetError> {
        // The server checks this too; a relative name would lead wherever the agent runs.
        if !validate_image_path(path) {
            return Err(TargetError::Relative);
        }
        if is_device_path(path) {
            return Err(TargetError::Device);
        }
        if is_being_read(path) {
            return Err(TargetError::Active);
        }
        let (dir, name) = locate(path, budget).map_err(TargetError::Place)?;
        let found = place::find(&dir, &name).map_err(TargetError::Place)?;
        let mut replaces = None;
        if let Some(found) = found {
            if !overwrite {
                return Err(TargetError::Exists);
            }
            match found.kind {
                Kind::File => {}
                Kind::Link => return Err(TargetError::Link),
                Kind::Folder => return Err(TargetError::Kind),
                Kind::Other => return Err(TargetError::Device),
            }
            if found.size < need {
                return Err(TargetError::TooSmall {
                    have: found.size,
                    need,
                });
            }
            // By the name, without following a link, and the size looked at once more on what was
            // opened: it is the file that was looked at.
            let old = dir.open_file(&name).map_err(TargetError::Open)?;
            let len = old.metadata().map_err(TargetError::Open)?.len();
            if len < need {
                return Err(TargetError::TooSmall { have: len, need });
            }
            replaces = Some(Replaced {
                key: found.key,
                old,
                len,
            });
        }
        let temporary = format!("{name}{TEMPORARY_END}");
        // What an earlier restore of this very target left behind.
        match dir.remove(&temporary) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(TargetError::Open(error))
            }
            _ => {}
        }
        // Only the agent's user may read it: an image holds a whole disk in the clear.
        let file = dir.create_private(&temporary).map_err(TargetError::Open)?;
        let len = replaces.as_ref().map_or(need, |old| old.len);
        if let Err(error) = file.set_len(len) {
            drop(file);
            let _ = dir.remove(&temporary);
            return Err(TargetError::Open(error));
        }
        Ok(Self {
            dir,
            name,
            temporary,
            file,
            replaces,
        })
    }

    /// What lies behind the image in a larger file stays as it was.
    fn copy_rest(&mut self, from: u64) -> Result<(), End> {
        let Some(replaced) = &mut self.replaces else {
            return Ok(());
        };
        let mut at = from;
        let mut bytes = vec![0u8; IMAGE_BLOCK_BYTES as usize];
        while at < replaced.len {
            let len = bytes.len().min((replaced.len - at) as usize);
            let copied = replaced
                .old
                .seek(SeekFrom::Start(at))
                .and_then(|_| replaced.old.read_exact(&mut bytes[..len]))
                .and_then(|()| self.file.seek(SeekFrom::Start(at)))
                .and_then(|_| self.file.write_all(&bytes[..len]));
            copied.map_err(|error| End::Write { at, error })?;
            at += len as u64;
        }
        Ok(())
    }

    /// The file as it is on disk, to be read back.
    fn reader(&self) -> Result<File, End> {
        self.dir
            .open_file(&self.temporary)
            .map_err(|error| End::ReadBack { at: 0, error })
    }

    /// The file gets its name: a new one only if nobody made something there meanwhile, one that
    /// replaces another only if that is still the same file.
    fn finish(self) -> Result<(), End> {
        let Self {
            dir,
            name,
            temporary,
            file,
            replaces,
        } = self;
        drop(file);
        let moved = match replaces {
            Some(Replaced { key, old, .. }) => {
                drop(old);
                match dir.look(&name) {
                    Ok(Some(now)) if now.key == key && now.kind == Kind::File => {
                        dir.replace(&temporary, &name)
                    }
                    Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                    Err(error) => Err(error),
                }
            }
            None => dir.place(&temporary, &name),
        };
        if let Err(error) = moved {
            let _ = dir.remove(&temporary);
            return Err(match error.kind() {
                io::ErrorKind::AlreadyExists => TargetError::Changed,
                _ => TargetError::Open(error),
            }
            .into());
        }
        dir.sync();
        Ok(())
    }

    /// Takes the file away again after an error. What was there is untouched.
    fn discard(self) {
        let Self {
            dir,
            temporary,
            file,
            ..
        } = self;
        drop(file);
        let _ = dir.remove(&temporary);
    }
}

struct Restorer {
    budget: place::Budget,
    order: ImageRestoreOrder,
    source: Source,
    fetcher: Fetcher,
    written: u64,
    reporter: Reporter,
}

impl Restorer {
    fn new(order: &ImageRestoreOrder, source: Source, budget: place::Budget) -> Self {
        let fetcher = Fetcher::new(
            source.api.clone(),
            source.control.clone(),
            source.handle.clone(),
            source.command,
        );
        let reporter = Reporter::new(
            source.api.clone(),
            source.control.clone(),
            source.handle.clone(),
            source.command,
        );
        Self {
            budget,
            order: order.clone(),
            source,
            fetcher,
            written: 0,
            reporter,
        }
    }

    fn run(&mut self) -> Result<Done, End> {
        let first = self.page(0)?;
        let parts = first.parts.clone();
        let bytes = total_bytes(&parts).ok_or(End::List)?;
        let mut target = Target::prepare(
            &self.order.target,
            self.order.overwrite,
            bytes,
            &self.budget,
        )?;
        let listed = first.clone();
        let result = self.write_all(&mut target, &parts, first).and_then(|()| {
            target.copy_rest(bytes)?;
            target
                .file
                .sync_all()
                .map_err(|error| End::Write { at: bytes, error })?;
            let mut written = target.reader()?;
            self.check(&mut written, &parts, listed)
        });
        match result {
            Ok(()) => {
                target.finish()?;
                Ok(Done {
                    parts: parts.len() as u64,
                    bytes,
                })
            }
            Err(end) => {
                target.discard();
                Err(end)
            }
        }
    }

    fn page(&self, number: u32) -> Result<ImagePage, End> {
        let Source {
            api,
            control,
            handle,
            command,
        } = &self.source;
        let asked = handle.block_on(api.restore_image_page(*command, number, control));
        let page = match asked {
            Ok(page) => page,
            Err(error) if error.status() == Some(410) => return Err(End::Damaged),
            Err(error) => return Err(error.into()),
        };
        // From the server, and possibly from another device: nothing is taken on trust.
        let fits = page.validate().is_ok() && page.page == number;
        fits.then_some(page).ok_or(End::List)
    }

    /// Goes through the pages of the list, one after the other, and gives each to `each`. The first
    /// is known already.
    fn pages(
        &mut self,
        parts: &[ImagePart],
        mut first: Option<ImagePage>,
        mut each: impl FnMut(&mut Self, &ImagePage, u64) -> Result<(), End>,
    ) -> Result<(), End> {
        let total = total_blocks(parts).ok_or(End::List)?;
        let (mut number, mut next) = (0u32, 0u64);
        while next < total {
            let page = match first.take() {
                Some(page) => page,
                None => self.page(number)?,
            };
            if page.parts != parts || page.first != next {
                return Err(End::List);
            }
            each(self, &page, next)?;
            next += page.blocks.len() as u64;
            number = number.checked_add(1).ok_or(End::List)?;
        }
        Ok(())
    }

    fn write_all(
        &mut self,
        target: &mut Target,
        parts: &[ImagePart],
        first: ImagePage,
    ) -> Result<(), End> {
        // What is written is a new file: it reads as zeros where nothing was written.
        let mut at = 0u64;
        self.pages(parts, Some(first), |this, page, _| {
            this.fetcher.turn_to(page.page, page.chunk_refs());
            let mut chunk = 0;
            for (block, len) in page.blocks.iter().zip(page.lengths()) {
                if let Some(reason) = this.source.control.halted() {
                    return Err(ApiError::Halted(reason).into());
                }
                let bytes;
                let data = match block {
                    Block::Zero => None,
                    Block::Chunk(_) => {
                        bytes = this.fetcher.get(chunk..chunk + 1)?;
                        chunk += 1;
                        Some(&bytes[..])
                    }
                };
                if let Some(data) = data {
                    let wrote = target
                        .file
                        .seek(SeekFrom::Start(at))
                        .and_then(|_| target.file.write_all(data));
                    wrote.map_err(|error| End::Write { at, error })?;
                }
                at += u64::from(len);
                this.written = at;
                this.report()?;
            }
            Ok(())
        })
    }

    /// Reads the target again, from its start, and compares every block with the list.
    fn check(&mut self, file: &mut File, parts: &[ImagePart], first: ImagePage) -> Result<(), End> {
        let mut at = 0u64;
        self.pages(parts, Some(first), |this, page, first| {
            for (index, (block, len)) in page.blocks.iter().zip(page.lengths()).enumerate() {
                if let Some(reason) = this.source.control.halted() {
                    return Err(ApiError::Halted(reason).into());
                }
                let mut bytes = vec![0u8; len as usize];
                let read = file
                    .seek(SeekFrom::Start(at))
                    .and_then(|_| file.read_exact(&mut bytes));
                read.map_err(|error| End::ReadBack { at, error })?;
                if Block::of(&bytes) != *block {
                    return Err(End::Differs {
                        block: first + index as u64,
                    });
                }
                at += u64::from(len);
                this.report()?;
            }
            Ok(())
        })
    }

    fn report(&mut self) -> Result<(), End> {
        Ok(self.reporter.report(self.written)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use crate::timing::Timing;

    /// Three blocks, the last one short, and the list that names them.
    fn image() -> (Vec<u8>, ImagePage) {
        let mut bytes: Vec<u8> = (0..2 * IMAGE_BLOCK_BYTES as usize + 5)
            .map(|at| (at * 7 % 251) as u8)
            .collect();
        bytes[IMAGE_BLOCK_BYTES as usize..2 * IMAGE_BLOCK_BYTES as usize].fill(0);
        let blocks = bytes
            .chunks(IMAGE_BLOCK_BYTES as usize)
            .map(Block::of)
            .collect();
        let page = ImagePage {
            page: 0,
            parts: vec![ImagePart {
                sector: None,
                len: bytes.len() as u64,
            }],
            first: 0,
            blocks,
        };
        (bytes, page)
    }

    fn restorer() -> Restorer {
        // Never asked: the list has one page and the count is not due.
        let api = Api::new("http://127.0.0.1:1", None, None, Timing::default()).unwrap();
        let source = Source {
            api,
            control: Control::idle(),
            handle: Handle::current(),
            command: 1,
        };
        let order = ImageRestoreOrder {
            disk: None,
            snapshot_id: 1,
            target: String::new(),
            overwrite: false,
        };
        Restorer::new(&order, source, place::Budget::default())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_target_holds_is_compared_with_the_list_block_by_block() {
        let dir = TempDir::new("image-check");
        let (bytes, page) = image();
        let place = dir.path().join("target.img");
        let mut restorer = restorer();
        let block = IMAGE_BLOCK_BYTES as usize;
        let flipped = |at: usize| {
            let mut changed = bytes.clone();
            changed[at] ^= 1;
            changed
        };
        let mut zero_block = bytes.clone();
        zero_block[block + 9] = 1;
        let cases: Vec<(Vec<u8>, Option<u64>)> = vec![
            (bytes.clone(), None),
            // One bit in a block of data, in the block of zeros, and in the short last one.
            (flipped(7), Some(0)),
            (zero_block, Some(1)),
            (flipped(bytes.len() - 1), Some(2)),
        ];
        tokio::task::spawn_blocking(move || {
            for (content, differs) in cases {
                std::fs::write(&place, content).unwrap();
                let mut file = File::open(&place).unwrap();
                let outcome = restorer.check(&mut file, &page.parts, page.clone());
                match (outcome, differs) {
                    (Ok(()), None) => {}
                    (Err(End::Differs { block }), Some(expected)) => assert_eq!(block, expected),
                    (other, expected) => panic!("{other:?} for {expected:?}"),
                }
            }
            // Cut short: the rest cannot be read back, which is no success either.
            std::fs::write(&place, &bytes[..block + 1]).unwrap();
            let mut file = File::open(&place).unwrap();
            let outcome = restorer.check(&mut file, &page.parts, page.clone());
            assert!(matches!(outcome, Err(End::ReadBack { .. })), "{outcome:?}");
        })
        .await
        .unwrap();
    }

    fn path_of(place: &std::path::Path) -> &str {
        place.to_str().unwrap()
    }

    #[test]
    fn a_source_that_is_read_is_never_a_target() {
        let dir = TempDir::new("image-active-target");
        let place = dir.path().join("disk.img");
        std::fs::write(&place, vec![1u8; 100]).unwrap();
        let path = path_of(&place);
        let reading = crate::image::Reading::begin(path);
        assert!(matches!(
            Target::prepare(path, true, 10, &Default::default()),
            Err(TargetError::Active)
        ));
        assert_eq!(std::fs::read(&place).unwrap(), vec![1u8; 100]);
        drop(reading);
        // Written over, a file stays whole until the new one is moved there.
        let target = Target::prepare(path, true, 10, &Default::default()).unwrap();
        assert_eq!(std::fs::read(&place).unwrap(), vec![1u8; 100]);
        target.discard();
        assert_eq!(std::fs::read(&place).unwrap(), vec![1u8; 100]);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        // Without a yes, what is there stays, and too little room is no room.
        assert!(matches!(
            Target::prepare(path, false, 10, &Default::default()),
            Err(TargetError::Exists)
        ));
        assert!(matches!(
            Target::prepare("disk.img", true, 10, &Default::default()),
            Err(TargetError::Relative)
        ));
        assert!(matches!(
            Target::prepare(path, true, 101, &Default::default()),
            Err(TargetError::TooSmall {
                have: 100,
                need: 101
            })
        ));
    }

    #[test]
    fn a_device_a_link_or_a_folder_is_no_target() {
        let dir = TempDir::new("image-bad-target");
        for device in [
            r"\\.\PhysicalDrive0",
            r"\\.\C:",
            "//./PhysicalDrive0",
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}",
            "/dev/sda",
            "/dev/null",
            "//dev//null",
        ] {
            assert!(
                matches!(
                    Target::prepare(device, true, 1, &Default::default()),
                    Err(TargetError::Device)
                ),
                "{device}"
            );
        }
        // Other spellings of a device on Windows never reach one either.
        #[cfg(windows)]
        for device in [
            "//./PhysicalDrive0",
            r"\\?\PhysicalDrive0",
            r"\\?\GLOBALROOT\Device\Harddisk0\DR0",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            "//?/GLOBALROOT/Device/Harddisk0/Partition0",
        ] {
            assert!(
                Target::prepare(device, true, 1, &Default::default()).is_err(),
                "{device}"
            );
        }
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert!(matches!(
            Target::prepare(path_of(&folder), true, 1, &Default::default()),
            Err(TargetError::Kind)
        ));
        // A folder that is not there is not made.
        let nowhere = dir.path().join("no").join("a.img");
        assert!(Target::prepare(path_of(&nowhere), true, 1, &Default::default()).is_err());
        assert!(!dir.path().join("no").exists());
        // A link is not followed to what it names, which stays as it is.
        let real = dir.path().join("real.img");
        std::fs::write(&real, vec![5u8; 10]).unwrap();
        let link = dir.path().join("link.img");
        if link_to(&real, &link) {
            assert!(matches!(
                Target::prepare(path_of(&link), true, 1, &Default::default()),
                Err(TargetError::Link)
            ));
            assert_eq!(std::fs::read(&real).unwrap(), vec![5u8; 10]);
            // Nor is a new file put where a link leads: the name is taken by it.
            assert!(matches!(
                Target::prepare(path_of(&link), false, 1, &Default::default()),
                Err(TargetError::Exists)
            ));
        }
    }

    #[cfg(unix)]
    fn link_to(real: &std::path::Path, link: &std::path::Path) -> bool {
        std::os::unix::fs::symlink(real, link).is_ok()
    }

    #[cfg(windows)]
    fn link_to(real: &std::path::Path, link: &std::path::Path) -> bool {
        // Needs the right to make links, which a developer or an administrator has.
        std::os::windows::fs::symlink_file(real, link).is_ok()
    }

    #[test]
    fn a_file_comes_where_the_admin_said_and_the_rest_of_a_larger_one_stays() {
        let dir = TempDir::new("image-finish");
        let place = dir.path().join("disk.img");
        let old: Vec<u8> = (0..100u8).collect();
        std::fs::write(&place, &old).unwrap();
        let mut target = Target::prepare(path_of(&place), true, 40, &Default::default()).unwrap();
        target.file.write_all(&[7u8; 40]).unwrap();
        target.copy_rest(40).unwrap();
        target.file.sync_all().unwrap();
        // Until it is finished, what was there is there.
        assert_eq!(std::fs::read(&place).unwrap(), old);
        target.finish().unwrap();
        let now = std::fs::read(&place).unwrap();
        assert_eq!(&now[..40], &[7u8; 40]);
        assert_eq!(&now[40..], &old[40..]);
        assert!(!dir.path().join("disk.img.hangar-backup-image.tmp").exists());

        // A new file goes where nothing is, and does not push aside what appears meanwhile.
        let fresh = dir.path().join("new.img");
        let target = Target::prepare(path_of(&fresh), false, 4, &Default::default()).unwrap();
        std::fs::write(&fresh, b"theirs").unwrap();
        assert!(matches!(
            target.finish(),
            Err(End::Target(TargetError::Changed))
        ));
        assert_eq!(std::fs::read(&fresh).unwrap(), b"theirs");
        assert!(!dir.path().join("new.img.hangar-backup-image.tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_new_image_is_for_its_user_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TempDir::new("image-mode");
        let place = dir.path().join("disk.img");
        let target = Target::prepare(path_of(&place), false, 4, &Default::default()).unwrap();
        target.file.sync_all().unwrap();
        target.finish().unwrap();
        let mode = std::fs::metadata(&place).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// On Windows a new file would inherit the rights of its folder, which on `C:/` are every user's.
    /// They are checked while the file is open and still empty: from its first moment on.
    #[cfg(windows)]
    #[test]
    fn a_new_image_is_for_the_system_the_administrators_and_its_user_alone() {
        let dir = TempDir::new("image-acl");
        let place = dir.path().join("disk.img");
        let target = Target::prepare(path_of(&place), false, 4, &Default::default()).unwrap();
        let temporary = dir.path().join("disk.img.hangar-backup-image.tmp");
        // Open, and not moved yet.
        let shown = std::process::Command::new("icacls")
            .arg(&temporary)
            .output()
            .unwrap();
        // The names are in the language of the system: count what is there instead. Exactly the
        // three of the rules, and nothing handed down from the folder, which icacls marks `(I)`.
        let text = String::from_utf8_lossy(&shown.stdout).to_lowercase();
        let entries = text.matches(":(").count();
        assert_eq!(entries, 3, "{text}");
        assert!(!text.contains("(i)"), "{text}");
        // And nobody else may delete or rename it while it is open.
        assert!(std::fs::rename(&temporary, dir.path().join("x")).is_err());
        target.discard();
    }
}

#[cfg(test)]
mod reasons {
    use super::*;

    #[test]
    fn a_server_that_fails_is_not_the_target() {
        let gone = not_restored(&End::Api(ApiError::Timeout));
        assert_eq!(gone.reason.code, reason::SERVER_UNREACHABLE);
        let odd = not_restored(&End::Api(ApiError::Answer));
        assert_eq!(odd.reason.code, reason::ENDED_EARLY);
    }
}
