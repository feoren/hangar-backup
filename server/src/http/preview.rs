//! A file of a snapshot for the eyes. Files are foreign: nothing in one ever runs in the origin of the
//! web interface (ADR 0007).

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use hangar_backup_protocol::ease::{MAX_PREVIEW_BYTES, MAX_PREVIEW_TEXT};
use hangar_backup_protocol::{Entry, EntryKind};

use super::download::{self, has_room, piece, room};
use super::error::{ApiError, ApiResult};
use super::reading::Reading;
use crate::app::App;
use crate::pixels::{Measure, Pixels, MAX_PIXELS};
use crate::preview::{media_type, text, HEAD_BYTES, PDF};
use crate::room::{bytes_with, Place};
use crate::store::StoreError;

/// Says that only the beginning of a text was sent.
const CUT: HeaderName = HeaderName::from_static("hangar-backup-cut");

/// A file may be cut into crumbs, and each is read and decrypted on its own.
const MAX_PIECES: usize = 1000;

/// So much of a picture is looked through for its size. Even megabytes of what a camera or an editor
/// writes in front of it are less.
const MAX_BEFORE_SIZE: usize = 8 * 1024 * 1024;

/// Beside a chunk: the beginning of the file, and the same once more as the text that goes out.
const BESIDE: usize = 2 * MAX_PREVIEW_TEXT as usize;

/// Nothing is loaded and nothing runs, and only the web interface itself may frame it.
const POLICY: &str = "default-src 'none'; frame-ancestors 'self'; sandbox";
/// The same without `sandbox`, in which not every browser starts its viewer. That one runs apart from
/// this origin, and the page of the web interface needs nothing for an `iframe` of its own origin.
const PDF_POLICY: &str = "default-src 'none'; frame-ancestors 'self'";

/// Room is refused to HEAD without waiting for any. `listed` is given back once there is some.
pub async fn answer(
    app: Arc<App>,
    reading: Reading,
    entry: Entry,
    method: Method,
    listed: Place,
) -> ApiResult<Response> {
    let EntryKind::File { size, chunks: all } = entry.kind else {
        return Err(StoreError::NotListed.into());
    };
    let person = reading.session.person();
    if method == Method::HEAD {
        has_room(&app, person, &all, BESIDE)?;
    }
    let place = room(&app, person, &all, BESIDE).await?;
    drop(listed);
    let most = usize::try_from(MAX_PREVIEW_TEXT).unwrap_or(usize::MAX);
    let mut begin = Vec::new();
    // Of a chunk only what belongs to the text that can be shown.
    let add = |begin: &mut Vec<u8>, piece: Vec<u8>| {
        let some = piece.len().min(most.saturating_sub(begin.len()));
        begin.extend_from_slice(&piece[..some]);
    };
    let mut chunks = all.iter().take(MAX_PIECES);
    let enough = |begin: &Vec<u8>, bytes: usize| begin.len() >= bytes;
    while !enough(&begin, HEAD_BYTES) {
        let Some(chunk) = chunks.next() else { break };
        begin.append(&mut piece(&app, *chunk).await?);
    }
    let (mut response, media, cut) = match media_type(&begin[..begin.len().min(HEAD_BYTES)]) {
        Some(_) if size > MAX_PREVIEW_BYTES => {
            return Err(too_large());
        }
        Some(media) => {
            let mut measure = Measure::of(media);
            let mut read = begin.len();
            let mut count = measure.feed(&begin);
            drop(begin);
            while count == Pixels::Unread && read < MAX_BEFORE_SIZE {
                let Some(chunk) = chunks.next() else { break };
                let piece = piece(&app, *chunk).await?;
                read += piece.len();
                count = measure.feed(&piece);
            }
            match count {
                Pixels::NoPicture => {}
                Pixels::Of(count) if count <= MAX_PIXELS => {}
                // One that does not tell its size could have any.
                Pixels::Of(_) | Pixels::Unread | Pixels::Unknown => return Err(too_large()),
            }
            drop(measure);
            let response = download::stream(app, reading, size, all, place).await?;
            (response, media, false)
        }
        None => {
            begin.truncate(most);
            begin.shrink_to_fit();
            let mut checked = 0;
            while !enough(&begin, most) {
                // Most of what is no text shows it early. Each look reads all of it again.
                if begin.len() >= 2 * checked {
                    if text(&begin, true).is_none() {
                        break;
                    }
                    checked = begin.len();
                }
                let Some(chunk) = chunks.next() else { break };
                add(&mut begin, piece(&app, *chunk).await?);
            }
            let cut = size > begin.len() as u64;
            let text = text(&begin, cut).ok_or_else(|| {
                ApiError::new(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "no_preview",
                    "this is no picture, PDF or text that can be shown",
                )
            })?;
            let text = bytes_with(text.into_bytes(), place);
            let response = Response::new(Body::from(text));
            (response, "text/plain; charset=utf-8", cut)
        }
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(media));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    let policy = if media == PDF { PDF_POLICY } else { POLICY };
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(policy),
    );
    headers.insert(header::CONTENT_DISPOSITION, download::inline(&entry.path));
    if cut {
        headers.insert(CUT, HeaderValue::from_static("1"));
    }
    Ok(response)
}

fn too_large() -> ApiError {
    ApiError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
        "the file is too large to look at; download it",
    )
}
