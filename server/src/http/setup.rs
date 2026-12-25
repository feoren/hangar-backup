//! Adding a computer (ADR 0004): the agent programs, the list of them, and the Windows installer
//! with the invite. Rules live in [`crate::agents`].

use std::io::{self, Read as _};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use axum::body::{Body as HttpBodyOf, Bytes, HttpBody};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::admin::{Downloads, InstallerRequest};
use hangar_backup_protocol::Target;
use hyper::body::{Frame, SizeHint};
use tokio::sync::{mpsc, OwnedSemaphorePermit};

use super::error::{ApiError, ApiResult};
use super::Body;
use crate::admin::AdminSession;
use crate::agents::{AgentsError, Program};
use crate::app::App;

/// Read from the disk at a time.
const PIECE_BYTES: usize = 64 * 1024;
/// Pieces read ahead of the client.
const AHEAD: usize = 1;
/// When a client turned away for too many downloads may ask again.
const BUSY_SECONDS: u64 = 10;
/// The name the browser saves the installer under.
const INSTALLER_NAME: &str = "hangar-backup-setup.exe";

impl From<AgentsError> for ApiError {
    fn from(error: AgentsError) -> Self {
        let (status, code) = match &error {
            AgentsError::Missing | AgentsError::NotWindows => (StatusCode::NOT_FOUND, "not_found"),
            AgentsError::Invite => (StatusCode::UNPROCESSABLE_ENTITY, "invite"),
            AgentsError::Io(_) => {
                eprintln!("error: {error}");
                return Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "the server has a problem; its log says more",
                );
            }
        };
        Self::new(status, code, error.to_string())
    }
}

/// `GET /downloads/{file}`, without a session: programs hold no secret.
pub async fn program(
    State(app): State<Arc<App>>,
    name: Result<Path<String>, PathRejection>,
) -> ApiResult<Response> {
    // A 404 of its own, not the page of the web interface: a script fetching a program must fail.
    let Ok(Path(name)) = name else {
        return Err(AgentsError::Missing.into());
    };
    let place = place(&app)?;
    let program = app.agents.open(&name).await?;
    Ok(send(program, place, &name, "no-cache"))
}

/// `GET /api/v1/downloads`
pub async fn list(_: AdminSession, State(app): State<Arc<App>>) -> ApiResult<Json<Downloads>> {
    Ok(Json(Downloads {
        targets: app.agents.targets().await?,
        pin: app.pin.clone(),
        fingerprint: app.fingerprint.map(|own| own.to_string()),
    }))
}

/// `POST /api/v1/installers/{target}`: the Windows agent with the invite behind its last byte.
pub async fn installer(
    _: AdminSession,
    State(app): State<Arc<App>>,
    target: Result<Path<String>, PathRejection>,
    Body(request): Body<InstallerRequest>,
) -> ApiResult<Response> {
    let target = target?
        .0
        .parse::<Target>()
        .map_err(|_| AgentsError::Missing)?;
    let place = place(&app)?;
    let program = app.agents.installer(target, &request.invite).await?;
    Ok(send(program, place, INSTALLER_NAME, "no-store"))
}

/// A place among the programs being sent, held until the last piece is read or the client is gone.
fn place(app: &App) -> ApiResult<OwnedSemaphorePermit> {
    app.program_downloads
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::busy(BUSY_SECONDS))
}

fn send(
    program: Program,
    place: OwnedSemaphorePermit,
    name: &str,
    cache: &'static str,
) -> Response {
    let size = program.size();
    let mut response = Response::new(HttpBodyOf::new(Sized {
        pieces: read(program, place),
        left: size,
    }));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    // Names of `Target` and `INSTALLER_NAME`: letters, digits, `-`, `_` and `.` only.
    let disposition = HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
        .unwrap_or(HeaderValue::from_static("attachment"));
    headers.insert(header::CONTENT_DISPOSITION, disposition);
    response
}

/// The file piece by piece, then the tail. The disk is read on the blocking threads, one piece at a
/// time, so a slow client holds none of them.
fn read(program: Program, place: OwnedSemaphorePermit) -> mpsc::Receiver<io::Result<Bytes>> {
    let (sender, pieces) = mpsc::channel(AHEAD);
    tokio::spawn(async move {
        // Given back when this ends.
        let _place = place;
        let Program { file, len, tail } = program;
        let mut file = Some(file.take(len));
        while let Some(mut reading) = file.take() {
            let read = tokio::task::spawn_blocking(move || {
                let mut piece = vec![0; PIECE_BYTES];
                let read = read_full(&mut reading, &mut piece).map(|count| {
                    piece.truncate(count);
                    Bytes::from(piece)
                });
                (reading, read)
            })
            .await;
            let piece = match read {
                Ok((rest, Ok(piece))) if !piece.is_empty() => {
                    file = Some(rest);
                    Ok(piece)
                }
                // The end: whether all came, the body says.
                Ok((_, Ok(_))) => break,
                Ok((_, Err(error))) => Err(error),
                Err(error) => Err(io::Error::other(error)),
            };
            let failed = piece.is_err();
            if let Err(error) = &piece {
                eprintln!("error: a download of a program breaks off: {error}");
            }
            // Fails once the client is gone.
            if sender.send(piece).await.is_err() || failed {
                return;
            }
        }
        if !tail.is_empty() {
            let _ = sender.send(Ok(Bytes::from(tail))).await;
        }
    });
    pieces
}

/// Fills the piece unless the file ends first; how much it holds.
fn read_full(file: &mut impl io::Read, piece: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < piece.len() {
        match file.read(&mut piece[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// A body of a known size: one that ends early is an error, not a shorter program.
struct Sized {
    pieces: mpsc::Receiver<io::Result<Bytes>>,
    left: u64,
}

impl HttpBody for Sized {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        Poll::Ready(match ready!(self.pieces.poll_recv(context)) {
            Some(Ok(bytes)) => match self.left.checked_sub(bytes.len() as u64) {
                Some(left) => {
                    self.left = left;
                    Some(Ok(Frame::data(bytes)))
                }
                // The file grew while it was read.
                None => Some(Err(io::Error::other(
                    "the program changed while it was sent",
                ))),
            },
            Some(Err(error)) => Some(Err(error)),
            None if self.left > 0 => Some(Err(io::ErrorKind::UnexpectedEof.into())),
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
