//! A folder of a snapshot as a ZIP, made while it is sent (ADR 0007).

use std::collections::hash_map::RandomState;
use std::collections::HashSet;
use std::hash::BuildHasher;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{header, HeaderValue, StatusCode, Version};
use axum::response::Response;
use hangar_backup_export::{SealError, Sealer};
use hangar_backup_protocol::{fold_case, Entry, EntryKind};
use hyper::body::Frame;
use tokio::sync::mpsc;

use super::download::{attachment, next_of, piece, BUSY_SECONDS};
use super::error::{ApiError, ApiResult};
use super::reading::{Continues, Reading};
use crate::app::App;
use crate::archive::{self, Item, Order};
use crate::clock::now_ms;
use crate::person::Person;
use crate::room::{bytes_with, Place};
use crate::store::StoreError;

/// Small files go out together in pieces of this size.
pub(super) const PIECE: usize = 64 * 1024;
/// Each piece can have the size of a chunk.
pub(super) const AHEAD: usize = 1;
/// How much the text file tells of what is not in the archive as it was.
const MAX_NOTES: usize = 10_000;
const MAX_NOTES_BYTES: usize = 4 * 1024 * 1024;
/// So many names are compared, which takes about 20 MiB. Beyond that nothing is said about twins.
const MAX_COMPARED: usize = 1_000_000;
/// No clock is further from UTC.
pub(super) const MAX_OFFSET_MINUTES: i32 = 14 * 60;

/// An answer without a length is whole only with its last chunk, which HTTP/1.0 does not have:
/// there the end of the connection is the end of the answer, so a download the server breaks off
/// would look like a whole one. Resetting the connection instead would not reach past a proxy,
/// so such a request gets no archive at all. nginx asks like this unless told otherwise.
pub fn needs_chunks(version: Version) -> ApiResult<()> {
    if version >= Version::HTTP_11 {
        return Ok(());
    }
    eprintln!(
        "error: a ZIP was asked for with HTTP/1.0 and refused; behind nginx set \
         `proxy_http_version 1.1;`"
    );
    Err(ApiError::new(
        StatusCode::HTTP_VERSION_NOT_SUPPORTED,
        "http_version",
        "this download needs HTTP/1.1; behind nginx set `proxy_http_version 1.1;`",
    ))
}

/// Damage at the beginning is an error, further on the download breaks off.
pub async fn answer(app: Arc<App>, reading: Reading, order: Order) -> ApiResult<Response> {
    let place = place(&app, reading.session.person())?;
    reading.go_on(&app).await?;
    let name = check(&app, &order).await?;
    Ok(begin(app, reading, order, &name, place, None))
}

/// The archive called `name`, after [`check`]. With a `sealer` the pieces are encrypted.
pub(super) fn begin(
    app: Arc<App>,
    reading: impl Continues,
    order: Order,
    name: &str,
    place: Place,
    sealer: Option<Sealer>,
) -> Response {
    let (pieces, received) = mpsc::channel(AHEAD);
    tokio::spawn(send(app, reading, order, pieces, place, sealer));
    response(name, received)
}

/// What [`answer`] would say before the archive, with the same reasons to refuse it. Takes no place.
pub async fn head(app: &App, reading: Reading, order: &Order) -> ApiResult<Response> {
    has_place(app, reading.session.person())?;
    reading.go_on(app).await?;
    Ok(head_of(&check(app, order).await?))
}

/// At most one for a member, and never the last one: that is the admin's.
pub(super) fn place(app: &App, person: Person) -> ApiResult<Place> {
    app.zips
        .try_take(person, 1)
        .ok_or_else(|| ApiError::busy(BUSY_SECONDS))
}

pub(super) fn has_place(app: &App, person: Person) -> ApiResult<()> {
    match app.zips.has(person, 1) {
        true => Ok(()),
        false => Err(ApiError::busy(BUSY_SECONDS)),
    }
}

/// The answer to HEAD for an archive that nobody takes.
pub(super) fn head_of(name: &str) -> Response {
    response(name, mpsc::channel(1).1)
}

/// The name of the archive, when it can be made.
pub(super) async fn check(app: &App, order: &Order) -> Result<String, StoreError> {
    if app.store.is_image(order.snapshot).await? {
        return Err(StoreError::NoFiles);
    }
    app.store
        .walk(order.snapshot, order.folder.as_deref())
        .await?;
    let name = match order.folder.as_deref() {
        Some(folder) if folder != "/" => {
            let above = archive::names_above(folder);
            archive::name_of(folder, above, false).map(|(name, _)| name)
        }
        _ => None,
    };
    Ok(name.unwrap_or_else(|| format!("backup-{}", order.snapshot)))
}

pub(super) fn response(name: &str, pieces: mpsc::Receiver<Piece>) -> Response {
    let mut response = Response::new(Body::new(Archive {
        pieces,
        rest: Bytes::new(),
    }));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        attachment(&format!("{name}.zip")),
    );
    response
}

pub(super) enum Piece {
    Bytes(Bytes),
    /// Only with it the archive is whole.
    End,
    Broken(StoreError),
}

struct Archive {
    pieces: mpsc::Receiver<Piece>,
    /// Of the last piece, what did not go out yet.
    rest: Bytes,
}

impl HttpBody for Archive {
    type Data = Bytes;
    type Error = StoreError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, StoreError>>> {
        while self.rest.is_empty() {
            match ready!(self.pieces.poll_recv(context)) {
                Some(Piece::Bytes(bytes)) => self.rest = bytes,
                Some(Piece::End) => return Poll::Ready(None),
                Some(Piece::Broken(error)) => return Poll::Ready(Some(Err(error))),
                // Without a length the browser takes only an error for a download that failed.
                None => return Poll::Ready(Some(Err(StoreError::Stopping))),
            }
        }
        Poll::Ready(Some(Ok(Frame::data(next_of(&mut self.rest)))))
    }
}

/// Why a download ends early.
enum Stop {
    /// The browser is gone.
    Gone,
    Broken(StoreError),
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        Self::Broken(error)
    }
}

impl From<SealError> for Stop {
    fn from(error: SealError) -> Self {
        Self::Broken(StoreError::Export(error))
    }
}

async fn send(
    app: Arc<App>,
    reading: impl Continues,
    order: Order,
    pieces: mpsc::Sender<Piece>,
    place: Place,
    sealer: Option<Sealer>,
) {
    let mut out = Out {
        app: &app,
        place: Arc::new(place),
        reading,
        pieces: &pieces,
        sealer,
        waiting: Vec::new(),
        sent: 0,
    };
    let last = match write(&app, &order, &mut out).await {
        Ok(()) => Piece::End,
        Err(Stop::Gone) => return,
        Err(Stop::Broken(error)) => {
            eprintln!("error: a download breaks off: {error}");
            Piece::Broken(error)
        }
    };
    let _ = pieces.send(last).await;
}

struct Out<'a, R> {
    app: &'a App,
    /// Goes along with every piece until the client has it.
    place: Arc<Place>,
    reading: R,
    pieces: &'a mpsc::Sender<Piece>,
    sealer: Option<Sealer>,
    waiting: Vec<u8>,
    /// Where the archive is, with what waits.
    sent: u64,
}

impl<R: Continues> Out<'_, R> {
    async fn write(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.waiting.extend(bytes);
        self.sent += bytes.len() as u64;
        match self.waiting.len() >= PIECE {
            true => self.flush().await,
            false => Ok(()),
        }
    }

    async fn flush(&mut self) -> Result<(), Stop> {
        let bytes = std::mem::take(&mut self.waiting);
        let bytes = match &mut self.sealer {
            Some(sealer) => sealer.seal(&bytes)?,
            None => bytes,
        };
        self.pass(bytes).await
    }

    /// What is left, and the end of an encrypted one.
    async fn finish(&mut self) -> Result<(), Stop> {
        self.flush().await?;
        match self.sealer.take() {
            Some(sealer) => self.pass(sealer.finish()?).await,
            None => Ok(()),
        }
    }

    async fn pass(&mut self, bytes: Vec<u8>) -> Result<(), Stop> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.reading.go_on(self.app).await?;
        self.pieces
            .send(Piece::Bytes(bytes_with(bytes, self.place.clone())))
            .await
            .map_err(|_| Stop::Gone)
    }
}

/// What a file list says about an entry of the archive. `None` for one that is not in it.
fn item(entry: &Entry, above: usize) -> Option<(Item, bool)> {
    let (size, packed, is_folder) = match &entry.kind {
        EntryKind::File { size, chunks } => {
            let pieces = chunks.iter().map(|chunk| u64::from(chunk.len));
            (*size, archive::packed_size(pieces), false)
        }
        EntryKind::Directory => (0, 0, true),
        EntryKind::Symlink { .. } => return None,
    };
    let (name, changed) = archive::name_of(&entry.path, above, is_folder)?;
    let item = Item {
        name,
        size,
        packed,
        modified_ns: entry.modified_ns,
        mode: entry.mode,
    };
    Some((item, changed))
}

/// The files, a text about what is missing, and the list of it all. The list is made from a second
/// pass through the backup, so only the check values are kept meanwhile.
async fn write<R: Continues>(app: &App, order: &Order, out: &mut Out<'_, R>) -> Result<(), Stop> {
    let offset = order
        .offset_minutes
        .clamp(-MAX_OFFSET_MINUTES, MAX_OFFSET_MINUTES);
    let folder = order.folder.as_deref();
    let above = folder.map_or(0, archive::names_above);
    let mut checks = Vec::new();
    let mut notes = Notes::default();
    let mut names = Names::default();
    let mut walk = app.store.walk(order.snapshot, folder).await?;
    while let Some(entry) = walk.next().await? {
        let Some((item, changed)) = item(&entry, above) else {
            // The root has no name of its own.
            if entry.path != "/" {
                let left_out = match entry.kind {
                    EntryKind::Symlink { .. } => "Left out, a link: ",
                    _ => "Left out, the path is too long: ",
                };
                notes.add(&[left_out, order.told(&entry.path)]);
            }
            continue;
        };
        notes.twins |= names.has_twin(&item.name);
        if changed {
            notes.add(&["Renamed: ", order.told(&entry.path), " -> ", &item.name]);
        }
        out.write(&archive::head(&item, offset)).await?;
        if let (EntryKind::File { chunks, .. }, false) = (entry.kind, item.is_empty()) {
            let mut check = crc32fast::Hasher::new();
            for chunk in chunks {
                let bytes = piece(app, chunk).await?;
                check.update(&bytes);
                let mut packed = Vec::with_capacity(bytes.len() + bytes.len() / 1000 + 16);
                archive::pack(&mut packed, &bytes);
                out.write(&packed).await?;
            }
            out.write(&archive::END_OF_FILE).await?;
            let check = check.finalize();
            out.write(&archive::tail(&item, check)).await?;
            checks.push(check);
        }
    }
    drop(names);
    let notes = notes.file();
    if let Some((item, text)) = &notes {
        let mut packed = Vec::new();
        archive::pack(&mut packed, text.as_bytes());
        out.write(&archive::head(item, offset)).await?;
        out.write(&packed).await?;
        out.write(&archive::END_OF_FILE).await?;
        out.write(&archive::tail(item, crc32fast::hash(text.as_bytes())))
            .await?;
    }

    let begin = out.sent;
    let (mut count, mut place) = (0, 0);
    let mut checks = checks.into_iter();
    let mut walk = app.store.walk(order.snapshot, folder).await?;
    while let Some(entry) = walk.next().await? {
        let Some((item, _)) = item(&entry, above) else {
            continue;
        };
        let check = match item.is_empty() {
            true => 0,
            false => checks.next().unwrap_or(0),
        };
        out.write(&archive::listed(&item, check, place, offset))
            .await?;
        count += 1;
        place += room(&item, offset);
    }
    if let Some((item, text)) = &notes {
        let check = crc32fast::hash(text.as_bytes());
        out.write(&archive::listed(item, check, place, offset))
            .await?;
        count += 1;
        place += room(item, offset);
    }
    // Both passes read the same encrypted list.
    debug_assert_eq!(place, begin);
    let len = out.sent - begin;
    out.write(&archive::end(count, begin, len)).await?;
    out.finish().await
}

/// How much of the archive a file takes.
fn room(item: &Item, offset_minutes: i32) -> u64 {
    let around = archive::head(item, offset_minutes).len() + archive::tail(item, 0).len();
    let packed = if item.is_empty() { 0 } else { item.packed };
    around as u64 + packed
}

/// What the archive does not have as the backup has it.
#[derive(Default)]
pub(super) struct Notes {
    text: String,
    count: usize,
    more: u64,
    /// Two names differ only in upper and lower case.
    pub(super) twins: bool,
}

/// The names so far, as hashes without their case.
#[derive(Default)]
pub(super) struct Names {
    hasher: RandomState,
    seen: HashSet<u64>,
}

impl Names {
    pub(super) fn has_twin(&mut self, name: &str) -> bool {
        let name = fold_case(name.trim_end_matches('/'));
        self.seen.len() < MAX_COMPARED && !self.seen.insert(self.hasher.hash_one(name))
    }
}

impl Notes {
    pub(super) fn add(&mut self, line: &[&str]) {
        if self.count >= MAX_NOTES || self.text.len() >= MAX_NOTES_BYTES {
            self.more += 1;
            return;
        }
        self.count += 1;
        for part in line {
            // One entry, one line, whatever its name holds.
            let plain = part.chars().map(|letter| match archive::misleads(letter) {
                true => ' ',
                false => letter,
            });
            self.text.extend(plain);
        }
        self.text.push_str("\r\n");
    }

    pub(super) fn file(self) -> Option<(Item, String)> {
        if self.count == 0 && !self.twins {
            return None;
        }
        let mut text = String::new();
        if self.twins {
            text.push_str(
                "Some names in this archive differ only in upper and lower case. Windows takes them \
                 for one, so unpacking may overwrite one with the other there.\r\n",
            );
        }
        if self.count > 0 {
            if self.twins {
                text.push_str("\r\n");
            }
            text.push_str(
                "These files and folders are in the backup, but not in this archive as they were. \
                 A restore brings them back unchanged.\r\n\r\n",
            );
            text.push_str(&self.text);
        }
        if self.more > 0 {
            text.push_str(&format!("And {} more.\r\n", self.more));
        }
        let item = Item {
            name: archive::NOTES.to_owned(),
            size: text.len() as u64,
            packed: archive::packed_size(std::iter::once(text.len() as u64)),
            modified_ns: now_ms().saturating_mul(1_000_000),
            mode: None,
        };
        Some((item, text))
    }
}
