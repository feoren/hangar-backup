//! A file of a snapshot as a download, chunk by chunk.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use axum::body::{Body, Bytes, HttpBody};
use axum::http::{header, HeaderValue};
use axum::response::Response;
use hangar_backup_protocol::{ChunkRef, Entry, EntryKind};
use hyper::body::{Frame, SizeHint};
use tokio::sync::mpsc;

use super::reading::Reading;
use crate::app::App;
use crate::store::{ObjectError, StoreError};

/// Chunks read ahead of the browser.
pub(super) const AHEAD: usize = 2;

pub(super) type Piece = Result<Bytes, StoreError>;

pub(super) struct Download {
    pub(super) pieces: mpsc::Receiver<Piece>,
    /// Bytes still to come. The browser knows the size, so one that ends early is no success.
    pub(super) left: u64,
}

impl HttpBody for Download {
    type Data = Bytes;
    type Error = StoreError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, StoreError>>> {
        Poll::Ready(match ready!(self.pieces.poll_recv(context)) {
            Some(Ok(bytes)) => {
                self.left = self.left.saturating_sub(bytes.len() as u64);
                Some(Ok(Frame::data(bytes)))
            }
            Some(Err(error)) => Some(Err(error)),
            None if self.left > 0 => Some(Err(StoreError::Stopping)),
            None => None,
        })
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.left)
    }
}

pub(super) async fn piece(app: &App, chunk: ChunkRef) -> Piece {
    let bytes = app.store.chunk(chunk.id).await?;
    // The size was promised from the list.
    if bytes.len() != chunk.len as usize {
        return Err(StoreError::Object(ObjectError::Mismatch));
    }
    Ok(bytes.into())
}

/// The whole file. Damage in its first chunk is an error, further on the download breaks off, also
/// when whoever reads it may no longer.
pub async fn answer(app: Arc<App>, reading: Reading, entry: Entry) -> Result<Response, StoreError> {
    let mut response = stream(app, reading, entry.kind).await?;
    set_headers(&mut response, &entry.path);
    Ok(response)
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

/// The content of a file, without a word about how to take it.
pub(super) async fn stream(
    app: Arc<App>,
    reading: Reading,
    kind: EntryKind,
) -> Result<Response, StoreError> {
    let EntryKind::File { size, chunks } = kind else {
        return Err(StoreError::NotListed);
    };
    let mut chunks = chunks.into_iter();
    let first = match chunks.next() {
        Some(chunk) => Some(piece(&app, chunk).await?),
        None => None,
    };
    let (sender, pieces) = mpsc::channel(AHEAD);
    tokio::spawn(async move {
        if let Some(first) = first {
            if sender.send(Ok(first)).await.is_err() {
                return;
            }
        }
        for chunk in chunks {
            let piece = match reading.go_on(&app).await {
                Ok(()) => piece(&app, chunk).await,
                Err(error) => Err(error),
            };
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
    Ok(Response::new(Body::new(Download { pieces, left: size })))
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
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._".contains(&byte) {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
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
            "attachment; filename*=UTF-8''%C3%84%20%22x%22%0D%0ASet-Cookie%3A%20a%3B.txt"
        );
    }
}
