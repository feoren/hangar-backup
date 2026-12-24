//! Partitions, folders and files out of the stored image of a disk. Closed to members.

use std::io::{Read as _, Write as _};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode, Version};
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::disk::{ImageEntries, ImagePartitions, ImageUnreadable};
use serde::Deserialize;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit};

use super::snapshots::note_download;
use crate::admin::{AdminSession, Session};
use crate::app::App;
use crate::archive::{self, Item};
use crate::http::download::{attachment, set_headers, Download, AHEAD};
use crate::http::error::{ApiError, ApiResult};
use crate::http::reading::Reading;
use crate::http::zip::{
    needs_chunks, Archive, Names, Notes, Piece, BUSY_SECONDS, MAX_OFFSET_MINUTES, PIECE as SMALL,
};
use crate::image_files::{
    self as images, Content, Files, Found, ImageFileError, Name, NodeKind, MAX_DEPTH,
};
use crate::store::StoreError;

/// Of a file, read and sent at once.
const PIECE: u64 = 1024 * 1024;
/// Names in one ZIP. The largest system disks have about a million files.
const MAX_ZIP_NAMES: usize = 4_000_000;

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

/// A download that broke off, for the log. The names in the image do not belong there.
fn broken(error: ImageFileError, snapshot: i64) -> StoreError {
    let error = match error {
        ImageFileError::Store(error) => error,
        _ => StoreError::Incomplete(snapshot),
    };
    eprintln!("error: a download breaks off: {error}");
    error
}

/// The whole file. Damage at its beginning is an error, further on the download breaks off.
pub(super) async fn file(
    _: AdminSession,
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let (snapshot, Query(query)) = (path?.0, query?);
    images::check(&app, snapshot).await?;
    let places = app.image_files.downloads.clone();
    let place = places
        .try_acquire_owned()
        .map_err(|_| ApiError::busy(BUSY_SECONDS))?;
    let reading = Reading { session, snapshot };
    let (sender, pieces) = mpsc::channel(AHEAD);
    let (begin, answer) = oneshot::channel();
    let (owned, runtime) = (app.clone(), Handle::current());
    tokio::task::spawn_blocking(move || {
        let _place = place;
        send_file(&owned, &runtime, reading, &query, begin, &sender);
    });
    let (name, bytes) = begun(answer.await)?;
    let mut response = Response::new(Body::new(Download {
        pieces,
        left: bytes,
    }));
    set_headers(&mut response, &name);
    note_download(&app, reading).await;
    Ok(response)
}

fn send_file(
    app: &Arc<App>,
    runtime: &Handle,
    reading: Reading,
    query: &FileQuery,
    begin: Begun<(String, u64)>,
    sender: &mpsc::Sender<Result<Bytes, StoreError>>,
) {
    let open = || {
        let disk = images::open(app.clone(), runtime.clone(), reading.snapshot)?;
        let mut files = Files::open(disk, query.partition)?;
        let found = files.find(&query.path)?;
        let content = match files.node(&found)?.kind {
            NodeKind::File { content, .. } => content.map_err(ImageFileError::Unreadable)?,
            NodeKind::Link => return Err(ImageFileError::Unreadable(ImageUnreadable::Link)),
            NodeKind::Folder => return Err(ImageFileError::NotFound),
        };
        let first = piece(&mut files, &content, 0)?;
        files.without_deadline();
        Ok((files, found.name, content, first))
    };
    let (mut files, name, content, first) = match open() {
        Ok(open) => open,
        Err(error) => {
            let _ = begin.send(Err(error));
            return;
        }
    };
    let mut at = first.len() as u64;
    if begin.send(Ok((name, content.bytes))).is_err()
        || sender.blocking_send(Ok(first.into())).is_err()
    {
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
        if sender.blocking_send(piece.map(Bytes::from)).is_err() || last {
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
pub(super) async fn zip(
    _: AdminSession,
    session: Session,
    version: Version,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<ZipQuery>, QueryRejection>,
) -> ApiResult<Response> {
    needs_chunks(version)?;
    let (snapshot, Query(query)) = (path?.0, query?);
    images::check(&app, snapshot).await?;
    let places = app.zip_downloads.clone();
    let place = places
        .try_acquire_owned()
        .map_err(|_| ApiError::busy(BUSY_SECONDS))?;
    let reading = Reading { session, snapshot };
    let (sender, pieces) = mpsc::channel(AHEAD);
    let (begin, answer) = oneshot::channel();
    let (owned, runtime) = (app.clone(), Handle::current());
    tokio::task::spawn_blocking(move || {
        send_zip(&owned, runtime, reading, &query, begin, &sender, place);
    });
    let name = begun(answer.await)?;
    let mut response = Response::new(Body::new(Archive { pieces }));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        attachment(&format!("{name}.zip")),
    );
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

fn send_zip(
    app: &Arc<App>,
    runtime: Handle,
    reading: Reading,
    query: &ZipQuery,
    begin: Begun<String>,
    sender: &mpsc::Sender<Piece>,
    _place: OwnedSemaphorePermit,
) {
    let open = || {
        let disk = images::open(app.clone(), runtime.clone(), reading.snapshot)?;
        let mut files = Files::open(disk, query.partition)?;
        let folder = files.find(&query.path)?;
        let modified = files.node(&folder)?.modified;
        let names = files.folder(&folder)?;
        files.without_deadline();
        let top = Top {
            number: folder.number,
            modified_ns: images::modified_ns(modified),
            names,
        };
        Ok((files, top))
    };
    let (files, top) = match open() {
        Ok(open) => open,
        Err(error) => {
            let _ = begin.send(Err(error));
            return;
        }
    };
    let name = match archive::name_of(&query.path, archive::names_above(&query.path), false) {
        Some((name, _)) => name,
        None => format!("backup-{}", reading.snapshot),
    };
    if begin.send(Ok(name)).is_err() {
        return;
    }
    let out = Out {
        app,
        runtime,
        reading,
        sender,
        waiting: Vec::new(),
        sent: 0,
    };
    let last = match Zip::new(files, out, query).write(top) {
        Ok(()) => Piece::End,
        Err(Stop::Gone) => return,
        Err(Stop::Broken(error)) => Piece::Broken(broken(error, reading.snapshot)),
    };
    let _ = sender.blocking_send(last);
}

struct Out<'a> {
    app: &'a App,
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
            .blocking_send(Piece::Bytes(bytes.into()))
            .map_err(|_| Stop::Gone)
    }
}

/// The list at the end of the archive, packed: that of a system disk has 150 MB.
struct List {
    packed: zstd::stream::write::Encoder<'static, Vec<u8>>,
    count: u64,
}

/// The chosen folder.
struct Top {
    number: u64,
    modified_ns: i64,
    names: Vec<Name>,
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
    seen: std::collections::HashSet<u64>,
    /// Names read so far.
    count: usize,
    with_streams: u64,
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

/// Memory does not fail; this only keeps the error of a library from becoming a panic.
fn packing(error: std::io::Error) -> Stop {
    StoreError::Object(error.into()).into()
}

impl<'a> Zip<'a> {
    fn new(files: Files, out: Out<'a>, query: &ZipQuery) -> Self {
        let offset = query.offset_minutes;
        let mut path = String::new();
        for name in query.path.split('/').filter(|name| !name.is_empty()) {
            path.push('/');
            path.push_str(name);
        }
        Self {
            files,
            out,
            offset_minutes: offset.clamp(-MAX_OFFSET_MINUTES, MAX_OFFSET_MINUTES),
            path,
            above: archive::names_above(&query.path),
            notes: Notes::default(),
            names: Names::default(),
            seen: std::collections::HashSet::new(),
            count: 0,
            with_streams: 0,
        }
    }

    fn write(mut self, top: Top) -> Result<(), Stop> {
        let mut list = List {
            packed: zstd::stream::write::Encoder::new(Vec::new(), 1).map_err(packing)?,
            count: 0,
        };
        self.seen.insert(top.number);
        self.count = top.names.len();
        // The chosen folder and those below it that are open.
        let mut above = std::mem::take(&mut self.path);
        if !above.is_empty() {
            self.add(&above, folder(top.modified_ns), None, &mut list)?;
        }
        let mut open = vec![(above.len(), top.names.into_iter())];
        while let Some((len, names)) = open.last_mut() {
            above.truncate(*len);
            let Some(name) = names.next() else {
                open.pop();
                continue;
            };
            if self.out.sender.is_closed() {
                return Err(Stop::Gone);
            }
            above.push('/');
            above.push_str(&name.name);
            if let Some(names) = self.entry(&above, &name, open.len(), &mut list)? {
                open.push((above.len(), names.into_iter()));
            }
        }
        self.end(list)
    }

    /// The names in it, when it is a folder.
    fn entry(
        &mut self,
        path: &str,
        name: &Name,
        depth: usize,
        list: &mut List,
    ) -> Result<Option<Vec<Name>>, Stop> {
        let node = match self.files.look(name)? {
            Ok(node) => node,
            Err(why) => return self.leave_out(path, why),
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
                let names = match self.files.names(&found) {
                    Ok(names) => names,
                    Err(ImageFileError::Unreadable(why)) => return self.leave_out(path, why),
                    Err(ImageFileError::Limit) => {
                        return self.leave_out(path, ImageUnreadable::Unsupported)
                    }
                    Err(error) => return Err(error.into()),
                };
                self.count += names.len();
                if self.count > MAX_ZIP_NAMES {
                    return Err(ImageFileError::Limit.into());
                }
                self.add(path, folder(modified_ns), None, list)?;
                Ok(Some(names))
            }
        }
    }

    fn leave_out(&mut self, path: &str, why: ImageUnreadable) -> Result<Option<Vec<Name>>, Stop> {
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
        let mut lines = zstd::stream::read::Decoder::new(&packed[..]).map_err(packing)?;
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
