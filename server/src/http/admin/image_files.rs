//! Partitions, folders and files out of the stored image of a disk. Closed to members.

use std::collections::{HashSet, VecDeque};
use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode, Version};
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::disk::{ImageEntries, ImagePartitions, ImageUnreadable};
use serde::Deserialize;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

use super::snapshots::note_download;
use crate::admin::{AdminSession, Session};
use crate::app::App;
use crate::archive::{self, Item};
use crate::http::download::{head_of as head_of_file, set_headers, Download, BUSY_SECONDS};
use crate::http::error::{ApiError, ApiResult};
use crate::http::reading::{Continues as _, Reading};
use crate::http::zip::{
    has_place, head_of as head_of_zip, needs_chunks, place as place_of_zip,
    response as zip_response, Names, Notes, Piece, AHEAD, MAX_OFFSET_MINUTES, PIECE as SMALL,
};
use crate::image_files::{
    self as images, Content, Disk, Failure, Files, Found, ImageFileError, Name, NodeKind, Watch,
    MAX_DEPTH,
};
use crate::room::bytes_with;
use crate::store::StoreError;

/// Of a file, read and sent at once.
const PIECE: u64 = 1024 * 1024;
/// Names in one ZIP. The largest system disks have about a million files.
const MAX_ZIP_NAMES: usize = 4_000_000;
/// Folders in one, which are remembered.
const MAX_ZIP_FOLDERS: usize = 1_000_000;
/// The list at the end of a ZIP, packed: about 40 bytes for each file.
const MAX_LIST_BYTES: usize = 64 * 1024 * 1024;
const LIST_PART: usize = 1024 * 1024;

#[derive(Deserialize)]
pub(super) struct FolderQuery {
    partition: u32,
    #[serde(default)]
    path: String,
    cursor: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct FileQuery {
    partition: u32,
    path: String,
}

#[derive(Deserialize)]
pub(super) struct ZipQuery {
    partition: u32,
    #[serde(default)]
    path: String,
    /// Of the browser's clock, minutes east of UTC.
    #[serde(default)]
    offset_minutes: i32,
}

impl From<ImageFileError> for ApiError {
    fn from(error: ImageFileError) -> Self {
        let (status, code) = match &error {
            ImageFileError::Store(_) => match error {
                ImageFileError::Store(error) => return error.into(),
                _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
            },
            ImageFileError::NotImage => (StatusCode::CONFLICT, "not_image"),
            ImageFileError::NoPartition | ImageFileError::NotFound => {
                (StatusCode::NOT_FOUND, "not_found")
            }
            ImageFileError::Query => (StatusCode::UNPROCESSABLE_ENTITY, "query"),
            ImageFileError::Limit => (StatusCode::CONFLICT, "image_limit"),
            ImageFileError::Gone => return StoreError::Stopping.into(),
            ImageFileError::Unreadable(why) => {
                let code = match why {
                    ImageUnreadable::Compressed => "image_compressed",
                    ImageUnreadable::Encrypted => "image_encrypted",
                    ImageUnreadable::Link => "image_link",
                    ImageUnreadable::Damaged => "image_damaged",
                    ImageUnreadable::Unsupported => "image_unsupported",
                };
                (StatusCode::CONFLICT, code)
            }
        };
        Self::new(status, code, error.to_string())
    }
}

pub(super) async fn partitions(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<ImagePartitions>> {
    let partitions = images::ask(&app, path?.0, images::partitions).await?;
    Ok(Json(partitions))
}

pub(super) async fn entries(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FolderQuery>, QueryRejection>,
) -> ApiResult<Json<ImageEntries>> {
    let (snapshot, Query(query)) = (path?.0, query?);
    let entries = images::ask(&app, snapshot, move |disk| {
        Files::open(disk, query.partition)?.entries(&query.path, query.cursor.as_deref())
    });
    Ok(Json(entries.await?))
}

/// What a download says before its first byte.
type Begun<T> = oneshot::Sender<Result<T, ImageFileError>>;

/// It panicked over what the image holds before it began.
fn begun<T>(
    answer: Result<Result<T, ImageFileError>, oneshot::error::RecvError>,
) -> Result<T, ImageFileError> {
    answer.unwrap_or(Err(ImageFileError::Unreadable(ImageUnreadable::Damaged)))
}

/// Ends the reading of a download that nobody takes any more, or no longer may, also while there is
/// nothing to send.
fn watch(
    app: &Arc<App>,
    runtime: &Handle,
    reading: Reading,
    is_gone: impl Fn() -> bool + Send + 'static,
) -> Watch {
    let (app, runtime) = (app.clone(), runtime.clone());
    let mut asked = Instant::now();
    Box::new(move || {
        if is_gone() {
            return Some(Failure::Gone);
        }
        if asked.elapsed() < app.image_files.check_every {
            return None;
        }
        let answer = runtime.block_on(reading.go_on(&app));
        asked = Instant::now();
        answer.err().map(Failure::Store)
    })
}

/// A download that broke off, for the log. The names in the image do not belong there.
fn broken(error: ImageFileError, snapshot: i64) -> StoreError {
    let error = match error {
        ImageFileError::Store(error) => error,
        ImageFileError::Gone => return StoreError::Stopping,
        _ => StoreError::Incomplete(snapshot),
    };
    eprintln!("error: a download breaks off: {error}");
    error
}

/// The whole file. Damage at its beginning is an error, further on the download breaks off.
/// HEAD tells what GET would, without a place among the downloads, the content or a line in the
/// activity.
pub(super) async fn file(
    _: AdminSession,
    session: Session,
    method: Method,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let (snapshot, Query(query)) = (path?.0, query?);
    images::check(&app, snapshot).await?;
    let places = app.image_files.downloads.clone();
    if method == Method::HEAD {
        if places.available_permits() == 0 {
            return Err(ApiError::busy(BUSY_SECONDS));
        }
        let file = images::ask(&app, snapshot, move |disk| BegunFile::open(disk, &query)).await?;
        return Ok(head_of_file(&file.name, file.content.bytes));
    }
    let place = places
        .try_acquire_owned()
        .map_err(|_| ApiError::busy(BUSY_SECONDS))?;
    // Finding it reads the names of whole folders, like a question.
    let opening = app.image_files.questions.clone().acquire_owned().await;
    let reading = Reading { session, snapshot };
    let (sender, pieces) = mpsc::channel(AHEAD);
    let (begin, answer) = oneshot::channel();
    let begin = (begin, opening);
    let (owned, runtime) = (app.clone(), Handle::current());
    tokio::task::spawn_blocking(move || {
        let place = Arc::new(place);
        send_file(&owned, &runtime, reading, &query, begin, &sender, &place);
    });
    let (name, bytes) = begun(answer.await)?;
    let mut response = Response::new(Body::new(Download::new(pieces, bytes)));
    set_headers(&mut response, &name);
    note_download(&app, reading).await;
    Ok(response)
}

/// A file up to its first piece.
struct BegunFile {
    files: Files,
    name: String,
    content: Content,
    first: Vec<u8>,
}

impl BegunFile {
    fn open(disk: Disk, query: &FileQuery) -> Result<Self, ImageFileError> {
        let mut files = Files::open(disk, query.partition)?;
        let found = files.find(&query.path)?;
        let content = match files.node(&found)?.kind {
            NodeKind::File { content, .. } => content.map_err(ImageFileError::Unreadable)?,
            NodeKind::Link => return Err(ImageFileError::Unreadable(ImageUnreadable::Link)),
            NodeKind::Folder => return Err(ImageFileError::NotFound),
        };
        let first = piece(&mut files, &content, 0)?;
        files.give(None);
        Ok(Self {
            files,
            name: found.name,
            content,
            first,
        })
    }
}

/// `place` goes along with every piece until the client has it.
fn send_file<P: Send + Sync + 'static>(
    app: &Arc<App>,
    runtime: &Handle,
    reading: Reading,
    query: &FileQuery,
    (begin, opening): (Begun<(String, u64)>, impl Send),
    sender: &mpsc::Sender<Result<Bytes, StoreError>>,
    place: &Arc<P>,
) {
    let open = || {
        let pieces = sender.clone();
        let watch = watch(app, runtime, reading, move || pieces.is_closed());
        let disk = images::open(app.clone(), runtime.clone(), reading.snapshot, watch)?;
        BegunFile::open(disk, query)
    };
    let BegunFile {
        mut files,
        name,
        content,
        first,
    } = match open() {
        Ok(open) => open,
        Err(error) => {
            let _ = begin.send(Err(error));
            return;
        }
    };
    drop(opening);
    let mut at = first.len() as u64;
    let first = bytes_with(first, place.clone());
    if begin.send(Ok((name, content.bytes))).is_err() || sender.blocking_send(Ok(first)).is_err() {
        return;
    }
    while at < content.bytes {
        let piece = match runtime.block_on(reading.go_on(app)) {
            Ok(()) => piece(&mut files, &content, at),
            Err(error) => Err(error.into()),
        };
        let piece = piece.map_err(|error| broken(error, reading.snapshot));
        at += piece.as_ref().map_or(0, |piece| piece.len() as u64);
        let last = piece.is_err();
        // Fails once the browser is gone.
        let piece = piece.map(|piece| bytes_with(piece, place.clone()));
        if sender.blocking_send(piece).is_err() || last {
            return;
        }
    }
}

fn piece(files: &mut Files, content: &Content, at: u64) -> Result<Vec<u8>, ImageFileError> {
    let mut bytes = vec![0; (content.bytes - at).min(PIECE) as usize];
    files.read(content, at, &mut bytes)?;
    Ok(bytes)
}

/// A folder, made into a ZIP while it is sent, like that of a backup of files.
/// HEAD as for a file.
pub(super) async fn zip(
    _: AdminSession,
    session: Session,
    method: Method,
    version: Version,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<ZipQuery>, QueryRejection>,
) -> ApiResult<Response> {
    needs_chunks(version)?;
    let (snapshot, Query(query)) = (path?.0, query?);
    images::check(&app, snapshot).await?;
    if method == Method::HEAD {
        has_place(&app, session.person())?;
        if app.image_files.zips.available_permits() == 0 {
            return Err(ApiError::busy(BUSY_SECONDS));
        }
        let name = images::ask(&app, snapshot, move |disk| {
            BegunZip::open(disk, &query, snapshot).map(|zip| zip.name)
        });
        return Ok(head_of_zip(&name.await?));
    }
    let own = app.image_files.zips.clone().try_acquire_owned();
    let own = own.map_err(|_| ApiError::busy(BUSY_SECONDS))?;
    let place = (own, place_of_zip(&app, session.person())?);
    let reading = Reading { session, snapshot };
    let (sender, pieces) = mpsc::channel(AHEAD);
    let (begin, answer) = oneshot::channel();
    let (owned, runtime) = (app.clone(), Handle::current());
    tokio::task::spawn_blocking(move || {
        let place = Arc::new(place);
        send_zip(&owned, runtime, reading, &query, begin, &sender, place);
    });
    let name = begun(answer.await)?;
    let response = zip_response(&name, pieces);
    note_download(&app, reading).await;
    Ok(response)
}

/// Why a ZIP ends early.
enum Stop {
    /// The browser is gone.
    Gone,
    Broken(ImageFileError),
}

impl From<ImageFileError> for Stop {
    fn from(error: ImageFileError) -> Self {
        Self::Broken(error)
    }
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        Self::Broken(error.into())
    }
}

/// A ZIP up to the names in the chosen folder.
struct BegunZip {
    files: Files,
    /// The name of the archive, and the path of the folder.
    name: String,
    path: String,
    top: Top,
}

impl BegunZip {
    fn open(disk: Disk, query: &ZipQuery, snapshot: i64) -> Result<Self, ImageFileError> {
        // As everywhere here, with a `/` before each name, or a first one could be taken for a drive.
        let mut path = String::new();
        for name in query.path.split('/').filter(|name| !name.is_empty()) {
            path.push('/');
            path.push_str(name);
        }
        let mut files = Files::open(disk, query.partition)?;
        let folder = files.find(&path)?;
        let modified = files.node(&folder)?.modified;
        let names = files.folder(&folder)?;
        let name = match archive::name_of(&path, archive::names_above(&path), false) {
            Some((name, _)) => name,
            None => format!("backup-{snapshot}"),
        };
        let top = Top {
            number: folder.number,
            modified_ns: images::modified_ns(modified),
            names,
        };
        Ok(Self {
            files,
            name,
            path,
            top,
        })
    }
}

fn send_zip<P: Send + Sync + 'static>(
    app: &Arc<App>,
    runtime: Handle,
    reading: Reading,
    query: &ZipQuery,
    begin: Begun<String>,
    sender: &mpsc::Sender<Piece>,
    place: Arc<P>,
) {
    let open = || {
        let pieces = sender.clone();
        let watch = watch(app, &runtime, reading, move || pieces.is_closed());
        let disk = images::open(app.clone(), runtime.clone(), reading.snapshot, watch)?;
        BegunZip::open(disk, query, reading.snapshot)
    };
    let BegunZip {
        files,
        name,
        path,
        top,
    } = match open() {
        Ok(open) => open,
        Err(error) => {
            let _ = begin.send(Err(error));
            return;
        }
    };
    if begin.send(Ok(name)).is_err() {
        return;
    }
    let out = Out {
        app,
        place,
        runtime,
        reading,
        sender,
        waiting: Vec::new(),
        sent: 0,
    };
    let last = match Zip::new(files, out, path, query.offset_minutes).write(top) {
        Ok(()) => Piece::End,
        Err(Stop::Gone) => return,
        Err(Stop::Broken(error)) => Piece::Broken(broken(error, reading.snapshot)),
    };
    let _ = sender.blocking_send(last);
}

struct Out<'a> {
    app: &'a App,
    /// Goes along with every piece until the client has it.
    place: Arc<dyn Send + Sync>,
    runtime: Handle,
    reading: Reading,
    sender: &'a mpsc::Sender<Piece>,
    waiting: Vec<u8>,
    /// Where the archive is, with what waits.
    sent: u64,
}

impl Out<'_> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.waiting.extend(bytes);
        self.sent += bytes.len() as u64;
        match self.waiting.len() >= SMALL {
            true => self.flush(),
            false => Ok(()),
        }
    }

    fn flush(&mut self) -> Result<(), Stop> {
        let bytes = std::mem::take(&mut self.waiting);
        if bytes.is_empty() {
            return Ok(());
        }
        self.runtime.block_on(self.reading.go_on(self.app))?;
        self.sender
            .blocking_send(Piece::Bytes(bytes_with(bytes, self.place.clone())))
            .map_err(|_| Stop::Gone)
    }
}

/// The list at the end of the archive, packed: that of a system disk has 150 MB.
struct List {
    packed: zstd::stream::write::Encoder<'static, Parts>,
    count: u64,
}

/// Bytes in pieces, so that they are never copied to make room for more.
#[derive(Default)]
struct Parts {
    parts: VecDeque<Vec<u8>>,
    /// Of the first one, already read.
    read: usize,
}

impl std::io::Write for Parts {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.parts.back().is_none_or(|part| part.len() == LIST_PART) {
            if self.parts.len() == MAX_LIST_BYTES / LIST_PART {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            self.parts.push_back(Vec::with_capacity(LIST_PART));
        }
        let Some(part) = self.parts.back_mut() else {
            return Ok(0);
        };
        let len = bytes.len().min(LIST_PART - part.len());
        part.extend(&bytes[..len]);
        Ok(len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Read for Parts {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let Some(part) = self.parts.front() else {
            return Ok(0);
        };
        let len = out.len().min(part.len() - self.read);
        out[..len].copy_from_slice(&part[self.read..self.read + len]);
        self.read += len;
        if self.read == part.len() {
            self.parts.pop_front();
            self.read = 0;
        }
        Ok(len)
    }
}

/// The chosen folder.
struct Top {
    number: u64,
    modified_ns: i64,
    names: images::Names,
}

struct Zip<'a> {
    files: Files,
    out: Out<'a>,
    offset_minutes: i32,
    /// The chosen folder, empty for the root, and how many names lie above it.
    path: String,
    above: usize,
    notes: Notes,
    names: Names,
    /// Folders that are in the archive: one that names a folder above it would never end.
    seen: HashSet<u64>,
    /// Names read so far.
    count: usize,
    with_streams: u64,
    /// Entries that no folder shows, and memory the names of the open folders take.
    hidden: u64,
    held: usize,
}

/// A folder the archive is in: how long its path is, the names still to come, and their memory.
struct Open {
    path: usize,
    names: std::vec::IntoIter<Name>,
    bytes: usize,
}

/// A folder of the archive, still without its name.
fn folder(modified_ns: i64) -> Item {
    Item {
        name: String::new(),
        size: 0,
        packed: 0,
        modified_ns,
        mode: None,
    }
}

/// Memory fails only at its limit; else this only keeps the error of a library from becoming a panic.
fn packing(error: std::io::Error) -> Stop {
    if error.kind() == std::io::ErrorKind::StorageFull {
        return ImageFileError::Limit.into();
    }
    StoreError::Object(error.into()).into()
}

impl<'a> Zip<'a> {
    fn new(files: Files, out: Out<'a>, path: String, offset: i32) -> Self {
        Self {
            files,
            out,
            offset_minutes: offset.clamp(-MAX_OFFSET_MINUTES, MAX_OFFSET_MINUTES),
            above: archive::names_above(&path),
            path,
            notes: Notes::default(),
            names: Names::default(),
            seen: HashSet::new(),
            count: 0,
            with_streams: 0,
            hidden: 0,
            held: 0,
        }
    }

    fn write(mut self, top: Top) -> Result<(), Stop> {
        let mut list = List {
            packed: zstd::stream::write::Encoder::new(Parts::default(), 1).map_err(packing)?,
            count: 0,
        };
        self.seen.insert(top.number);
        // The chosen folder and those below it that are open.
        let mut above = std::mem::take(&mut self.path);
        if !above.is_empty() {
            self.add(&above, folder(top.modified_ns), None, &mut list)?;
        }
        let mut open = vec![self.enter(above.len(), top.names)?];
        while let Some(folder) = open.last_mut() {
            above.truncate(folder.path);
            let Some(name) = folder.names.next() else {
                self.held -= folder.bytes;
                open.pop();
                continue;
            };
            if self.out.sender.is_closed() {
                return Err(Stop::Gone);
            }
            above.push('/');
            above.push_str(&name.name);
            if let Some(names) = self.entry(&above, &name, open.len(), &mut list)? {
                open.push(self.enter(above.len(), names)?);
            }
        }
        self.end(list)
    }

    fn enter(&mut self, path: usize, folder: images::Names) -> Result<Open, Stop> {
        self.count += folder.names.len();
        if self.count > MAX_ZIP_NAMES || self.seen.len() > MAX_ZIP_FOLDERS {
            return Err(ImageFileError::Limit.into());
        }
        self.hidden += folder.hidden;
        self.held += folder.bytes;
        Ok(Open {
            path,
            names: folder.names.into_iter(),
            bytes: folder.bytes,
        })
    }

    /// The names in it, when it is a folder.
    fn entry(
        &mut self,
        path: &str,
        name: &Name,
        depth: usize,
        list: &mut List,
    ) -> Result<Option<images::Names>, Stop> {
        if name.is_again {
            self.notes
                .add(&["Left out, the folder has this name twice: ", path]);
            return Ok(None);
        }
        // For this entry alone: one that takes forever must not keep the others.
        self.files.give(Some(self.out.app.image_files.patience));
        let node = match self.files.look(name) {
            Ok(Ok(node)) => node,
            Ok(Err(why)) => return self.leave_out(path, why),
            Err(ImageFileError::Limit) => return self.leave_out_large(path),
            Err(error) => return Err(error.into()),
        };
        let modified_ns = images::modified_ns(node.modified);
        match node.kind {
            NodeKind::Link => self.leave_out(path, ImageUnreadable::Link),
            NodeKind::File {
                content: Err(why), ..
            } => self.leave_out(path, why),
            NodeKind::File {
                bytes,
                content: Ok(content),
                has_streams,
            } => {
                self.with_streams += u64::from(has_streams);
                let item = Item {
                    name: String::new(),
                    size: bytes,
                    packed: packed_size(bytes),
                    modified_ns,
                    mode: None,
                };
                self.add(path, item, Some(&content), list)?;
                Ok(None)
            }
            NodeKind::Folder => {
                if depth >= MAX_DEPTH {
                    self.notes.add(&["Left out, too deep: ", path]);
                    return Ok(None);
                }
                if !self.seen.insert(name.number) {
                    return self.leave_out(path, ImageUnreadable::Damaged);
                }
                let found = Found {
                    name: String::new(),
                    number: name.number,
                    sequence: name.sequence,
                };
                let room = images::MAX_NAMES_BYTES.saturating_sub(self.held);
                let names = match self.files.names(&found, room) {
                    Ok(names) => names,
                    Err(ImageFileError::Unreadable(why)) => return self.leave_out(path, why),
                    Err(ImageFileError::Limit) => return self.leave_out_large(path),
                    Err(error) => return Err(error.into()),
                };
                self.add(path, folder(modified_ns), None, list)?;
                Ok(Some(names))
            }
        }
    }

    fn leave_out_large(&mut self, path: &str) -> Result<Option<images::Names>, Stop> {
        self.notes.add(&[
            "Left out, too large or takes too long to read out of an image: ",
            path,
        ]);
        Ok(None)
    }

    fn leave_out(
        &mut self,
        path: &str,
        why: ImageUnreadable,
    ) -> Result<Option<images::Names>, Stop> {
        let text = match why {
            ImageUnreadable::Compressed => "Left out, compressed by Windows: ",
            ImageUnreadable::Encrypted => "Left out, encrypted by Windows: ",
            ImageUnreadable::Link => "Left out, a link: ",
            ImageUnreadable::Damaged => "Left out, damaged in the image: ",
            ImageUnreadable::Unsupported => "Left out, cannot be read out of an image: ",
        };
        self.notes.add(&[text, path]);
        Ok(None)
    }

    fn add(
        &mut self,
        path: &str,
        mut item: Item,
        content: Option<&Content>,
        list: &mut List,
    ) -> Result<(), Stop> {
        let Some((name, changed)) = archive::name_of(path, self.above, content.is_none()) else {
            self.notes.add(&["Left out, the path is too long: ", path]);
            return Ok(());
        };
        self.notes.twins |= self.names.has_twin(&name);
        if changed {
            self.notes.add(&["Renamed: ", path, " -> ", &name]);
        }
        item.name = name;
        let begin = self.out.sent;
        self.out.write(&archive::head(&item, self.offset_minutes))?;
        let mut check = crc32fast::Hasher::new();
        if let Some(content) = content.filter(|_| !item.is_empty()) {
            // As long as it takes; whoever reads it is watched.
            self.files.give(None);
            let mut at = 0;
            while at < content.bytes {
                let bytes = piece(&mut self.files, content, at)?;
                at += bytes.len() as u64;
                check.update(&bytes);
                let mut packed = Vec::with_capacity(bytes.len() + bytes.len() / 1000 + 16);
                archive::pack(&mut packed, &bytes);
                self.out.write(&packed)?;
            }
            self.out.write(&archive::END_OF_FILE)?;
        }
        let check = check.finalize();
        self.out.write(&archive::tail(&item, check))?;
        self.list(&item, check, begin, list)
    }

    fn list(&self, item: &Item, check: u32, begin: u64, list: &mut List) -> Result<(), Stop> {
        let line = archive::listed(item, check, begin, self.offset_minutes);
        list.count += 1;
        list.packed.write_all(&line).map_err(packing)
    }

    /// The text about what is missing, and the list of it all.
    fn end(mut self, mut list: List) -> Result<(), Stop> {
        if self.with_streams > 0 {
            let count = self.with_streams.to_string();
            let text = " files have further contents (alternate data streams), which are left out.";
            self.notes.add(&[&count, text]);
        }
        if self.hidden > 0 {
            let count = self.hidden.to_string();
            let text =
                " entries that only the file system shows (a short name without a long one, or a \
                        file of its own) are left out.";
            self.notes.add(&[&count, text]);
        }
        if let Some((item, text)) = std::mem::take(&mut self.notes).file() {
            let begin = self.out.sent;
            let mut packed = Vec::new();
            archive::pack(&mut packed, text.as_bytes());
            let check = crc32fast::hash(text.as_bytes());
            self.out.write(&archive::head(&item, self.offset_minutes))?;
            self.out.write(&packed)?;
            self.out.write(&archive::END_OF_FILE)?;
            self.out.write(&archive::tail(&item, check))?;
            self.list(&item, check, begin, &mut list)?;
        }
        let begin = self.out.sent;
        let packed = list.packed.finish().map_err(packing)?;
        let mut lines = zstd::stream::read::Decoder::new(packed).map_err(packing)?;
        let mut part = vec![0; SMALL];
        loop {
            let len = lines.read(&mut part).map_err(packing)?;
            if len == 0 {
                break;
            }
            self.out.write(&part[..len])?;
        }
        let len = self.out.sent - begin;
        self.out.write(&archive::end(list.count, begin, len))?;
        self.out.flush()
    }
}

/// Of a file that goes through in pieces of [`PIECE`].
fn packed_size(bytes: u64) -> u64 {
    let end = archive::END_OF_FILE.len() as u64;
    let of = |len: u64| archive::packed_size(std::iter::once(len)) - end;
    bytes / PIECE * of(PIECE) + of(bytes % PIECE) + end
}
