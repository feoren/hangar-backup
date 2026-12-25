//! A file of a snapshot as a download, chunk by chunk.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use hangar_backup_protocol::{ChunkRef, Entry, EntryKind};
use hyper::body::{Frame, SizeHint};
use tokio::sync::{mpsc, Semaphore};

use super::error::{ApiError, ApiResult};
use super::reading::{Continues, Reading};
use crate::app::App;
use crate::archive::misleads;
use crate::person::Person;
use crate::room::{bytes_with, Place, Room};
use crate::store::{ObjectError, StoreError};

/// Asks a browser that finds every place taken to come again.
pub(super) const BUSY_SECONDS: u64 = 30;
/// So long a download waits for one before: somebody who saves many files at once, or looks through
/// pictures, must not hear of the limit.
pub(super) const PATIENCE: Duration = Duration::from_secs(3);
/// Chunks read ahead of the browser, as far as the room of the download holds them.
const CHUNKS_AHEAD: usize = 8;
/// Goes out at once, whatever the size of a chunk.
const PIECE: usize = 64 * 1024;
const KIB: usize = 1024;

pub(super) type Piece = Result<Bytes, StoreError>;

pub(super) struct Download {
    pieces: mpsc::Receiver<Piece>,
    /// Of the last piece, what did not go out yet.
    rest: Bytes,
    /// Bytes still to come. The browser knows the size, so one that ends early is no success.
    left: u64,
}

impl Download {
    pub(super) fn new(pieces: mpsc::Receiver<Piece>, bytes: u64) -> Self {
        Self {
            pieces,
            rest: Bytes::new(),
            left: bytes,
        }
    }
}

/// What goes out next of `rest`.
pub(super) fn next_of(rest: &mut Bytes) -> Bytes {
    rest.split_to(rest.len().min(PIECE))
}

impl HttpBody for Download {
    type Data = Bytes;
    type Error = StoreError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, StoreError>>> {
        while self.rest.is_empty() {
            match ready!(self.pieces.poll_recv(context)) {
                Some(Ok(bytes)) => self.rest = bytes,
                Some(Err(error)) => return Poll::Ready(Some(Err(error))),
                None if self.left > 0 => return Poll::Ready(Some(Err(StoreError::Stopping))),
                None => return Poll::Ready(None),
            }
        }
        let next = next_of(&mut self.rest);
        self.left = self.left.saturating_sub(next.len() as u64);
        Poll::Ready(Some(Ok(Frame::data(next))))
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

pub(super) async fn piece(app: &App, chunk: ChunkRef) -> Result<Vec<u8>, StoreError> {
    let bytes = app.store.chunk(chunk.id).await?;
    // The size was promised from the list.
    if bytes.len() != chunk.len as usize {
        return Err(StoreError::Object(ObjectError::Mismatch));
    }
    Ok(bytes)
}

/// The largest chunk, in bytes. Never 0.
fn largest(chunks: &[ChunkRef]) -> usize {
    let most = chunks.iter().map(|chunk| chunk.len as usize).max();
    most.unwrap_or(0).max(1)
}

/// In KiB, for one chunk in memory, the list of them all and `more` bytes. A list that is larger
/// than what one person gets is cut to that, or nobody could ever read the file.
pub(super) fn units(room: &Room, chunks: &[ChunkRef], more: usize) -> u32 {
    let bytes = largest(chunks) + size_of_val(chunks) + more;
    let units = bytes.div_ceil(KIB).min(room.most());
    u32::try_from(units).unwrap_or(u32::MAX)
}

/// Room in memory for reading a file, which its last byte gives back.
pub(super) async fn room(
    app: &App,
    person: Person,
    chunks: &[ChunkRef],
    more: usize,
) -> ApiResult<Place> {
    let units = units(&app.downloads, chunks, more);
    let place = app.downloads.take(person, units, PATIENCE).await;
    place.ok_or_else(|| ApiError::busy(BUSY_SECONDS))
}

/// The same answer for HEAD, without taking any.
pub(super) fn has_room(
    app: &App,
    person: Person,
    chunks: &[ChunkRef],
    more: usize,
) -> ApiResult<()> {
    let units = units(&app.downloads, chunks, more);
    match app.downloads.has(person, units) {
        true => Ok(()),
        false => Err(ApiError::busy(BUSY_SECONDS)),
    }
}

/// The whole file. Damage in its first chunk is an error, further on the download breaks off, also
/// when whoever reads it may no longer. `listed` is given back once there is room.
pub async fn answer(
    app: Arc<App>,
    reading: Reading,
    entry: Entry,
    listed: Place,
) -> ApiResult<Response> {
    let EntryKind::File { size, chunks } = entry.kind else {
        return Err(StoreError::NotListed.into());
    };
    let place = room(&app, reading.session.person(), &chunks, 0).await?;
    drop(listed);
    let mut response = stream(app, reading, size, chunks, place).await?;
    set_headers(&mut response, &entry.path);
    Ok(response)
}

/// What [`answer`] would say before the content, with the same reasons to refuse it.
pub async fn head(app: &App, reading: Reading, entry: &Entry) -> ApiResult<Response> {
    let EntryKind::File { size, chunks } = &entry.kind else {
        return Err(StoreError::NotListed.into());
    };
    has_room(app, reading.session.person(), chunks, 0)?;
    if let Some(chunk) = chunks.first() {
        piece(app, *chunk).await?;
    }
    Ok(head_of(&entry.path, *size))
}

/// The answer to HEAD for a file, whose content nobody takes.
pub(super) fn head_of(path: &str, bytes: u64) -> Response {
    let (_, pieces) = mpsc::channel(1);
    let mut response = Response::new(Body::new(Download::new(pieces, bytes)));
    set_headers(&mut response, path);
    response
}

/// Says that the answer is a file to be saved, with the last name of `path`.
pub(super) fn set_headers(response: &mut Response, path: &str) {
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    // Whatever the file holds, the browser must not show it as a page of this server.
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    headers.insert(header::CONTENT_DISPOSITION, attachment(path));
}

/// The content of a file, without a word about how to take it. Never more of it is in memory than
/// its largest chunk has, which is what `place` stands for: the next one is read when it fits.
pub(super) async fn stream(
    app: Arc<App>,
    reading: impl Continues,
    size: u64,
    chunks: Vec<ChunkRef>,
    place: Place,
) -> Result<Response, StoreError> {
    let window = Arc::new(Semaphore::new(largest(&chunks)));
    // With the last byte the client takes, or with the last chunk that is read, whichever is later.
    let place = Arc::new(place);
    let mut chunks = chunks.into_iter();
    let first = match chunks.next() {
        Some(chunk) => {
            let fits = window.clone().acquire_many_owned(chunk.len).await;
            let fits = fits.map_err(|_| StoreError::Stopping)?;
            Some(bytes_with(piece(&app, chunk).await?, (fits, place.clone())))
        }
        None => None,
    };
    let (sender, pieces) = mpsc::channel(CHUNKS_AHEAD);
    tokio::spawn(async move {
        if let Some(first) = first {
            if sender.send(Ok(first)).await.is_err() {
                return;
            }
        }
        for chunk in chunks {
            let fits = tokio::select! {
                fits = window.clone().acquire_many_owned(chunk.len) => fits,
                // What waits to go out is gone with the browser.
                () = sender.closed() => return,
            };
            let Ok(fits) = fits else { return };
            let piece = match reading.go_on(&app).await {
                Ok(()) => piece(&app, chunk).await,
                Err(error) => Err(error),
            };
            let piece = piece.map(|piece| bytes_with(piece, (fits, place.clone())));
            if let Err(error) = &piece {
                eprintln!("error: a download breaks off: {error}");
            }
            let last = piece.is_err();
            // Fails once the browser is gone.
            if sender.send(piece).await.is_err() || last {
                return;
            }
        }
    });
    Ok(Response::new(Body::new(Download::new(pieces, size))))
}

/// To be saved.
pub(super) fn attachment(path: &str) -> HeaderValue {
    disposition("attachment", path)
}

/// To be shown, with the name for whoever saves it from there.
pub(super) fn inline(path: &str) -> HeaderValue {
    disposition("inline", path)
}

/// The kind with the file's name in the form of RFC 8187, where every byte that could mean
/// something in a header is written in hex.
fn disposition(kind: &'static str, path: &str) -> HeaderValue {
    let name = path.rsplit('/').next().unwrap_or_default();
    let mut text = format!("{kind}; filename*=UTF-8''");
    // What turns the name around would hide its ending from whoever saves it.
    let plain = name.chars().map(|letter| match misleads(letter) {
        true => '_',
        false => letter,
    });
    for letter in plain {
        if letter.is_ascii_alphanumeric() || "-._".contains(letter) {
            text.push(letter);
        } else {
            for byte in letter.encode_utf8(&mut [0; 4]).bytes() {
                text.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    HeaderValue::from_str(&text).unwrap_or(HeaderValue::from_static(kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_break_out_of_its_header() {
        assert_eq!(
            attachment("/home/me/Ä \"x\"\r\nSet-Cookie: a;.txt"),
            "attachment; filename*=UTF-8''%C3%84%20%22x%22__Set-Cookie%3A%20a%3B.txt"
        );
        assert_eq!(
            attachment("/home/photo\u{202E}gpj.exe"),
            "attachment; filename*=UTF-8''photo_gpj.exe"
        );
    }
}
