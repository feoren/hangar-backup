//! `/agent/v1`: the agents.

use std::collections::HashSet;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body as AnswerBody, Bytes, HttpBody};
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use hangar_backup_protocol::agent::{
    ChunkQuery, CoverPage, DevicePause, EnrollRequest, EnrollResponse, EntryPage,
    EntryPageResponse, MissingChunks, PollResponse, Progress, ProgressResponse, RestoreCount,
    StartRun, StartedRun, MAX_CHUNK_QUERY, MAX_PAGE_BYTES,
};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::proof::{
    FileProof, ProofAnswer, ProofRequest, ReadTicket, READ_TICKETS_HEADER,
};
use hangar_backup_protocol::{ChunkId, MAX_CHUNK_BYTES, PROTOCOL_HEADER, PROTOCOL_VERSION};
use hyper::body::{Frame, SizeHint};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use tokio::sync::watch;
use tokio::time::Instant;

use super::error::{bad_request, ApiError, ApiResult};
use super::{Body, Client};
use crate::app::{App, PAGE_ROOM};
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::commands::Opened;
use crate::devices::DeviceError;
use crate::jobs::JobsError;
use crate::limits::Pace;
use crate::room::bytes_with;
use crate::store::{NewRun, RunOf};

/// The device a request comes from. Only [`require_token`] makes one.
#[derive(Debug, Clone, Copy)]
struct DeviceId(i64);

pub fn router(app: &Arc<App>) -> Router<Arc<App>> {
    let with_token = Router::new()
        .route("/poll", get(poll))
        .route("/pause", put(pause))
        .route("/runs", post(start_run))
        .route("/runs/{id}/progress", post(progress))
        .route("/commands/{id}/progress", post(restore_progress))
        .route("/commands/{id}/listing", post(listing))
        .route_layer(from_fn_with_state(app.clone(), require_token));
    Router::new()
        .route("/enroll", post(enroll))
        .merge(with_token)
        .layer(from_fn(require_protocol))
}

/// Routes with large bodies or much work, with a deadline of their own.
pub fn uploads(app: &Arc<App>) -> Router<Arc<App>> {
    Router::new()
        .route("/chunks/missing", post(missing_chunks))
        .route("/chunks/{id}", put(put_chunk))
        .route("/runs/{id}/entries", post(put_page))
        .route("/runs/{id}/earlier/{run}", get(earlier_files))
        .route("/runs/{id}/finish", post(finish))
        .route("/commands/{id}/entries", get(restore_entries))
        .route("/commands/{id}/image", get(restore_image_page))
        .route("/runs/{id}/blocks", post(put_image_page))
        .route("/commands/{id}/chunks/{chunk}", get(restore_chunk))
        .route("/commands/{id}/proof", get(proof_request).post(check_proof))
        .route("/commands/{id}/result", post(command_result))
        .route_layer(from_fn_with_state(app.clone(), require_token))
        .layer(from_fn(require_protocol))
}

async fn require_protocol(request: Request, next: Next) -> Response {
    let version = request
        .headers()
        .get(PROTOCOL_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.parse::<u32>().ok());
    if version != Some(PROTOCOL_VERSION) {
        return ApiError::new(
            StatusCode::UPGRADE_REQUIRED,
            "protocol",
            format!(
                "this server speaks protocol version {PROTOCOL_VERSION}; update agent or server"
            ),
        )
        .into_response();
    }
    next.run(request).await
}

async fn require_token(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(DeviceError::Token)?;
    // Before it is let in, so that nothing is missed.
    let mut gone = app.gone.subscribe();
    let id = app.devices.authenticate(token).await?;
    request.extensions_mut().insert(DeviceId(id));
    tokio::select! {
        biased;
        Ok(_) = gone.wait_for(|gone| gone.contains(&id)) => Err(DeviceError::Token.into()),
        answer = next.run(request) => Ok(answer),
    }
}

async fn enroll(
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<EnrollRequest>,
) -> ApiResult<Json<EnrollResponse>> {
    let guesser = Guesser::Address(client.0);
    app.attempts
        .begin(guesser, now_ms())
        .map_err(ApiError::too_many_attempts)?;
    let result = app.devices.enroll(&request, now_ms()).await;
    // Also after success: an invite says nothing about the password, which shares this limit.
    if !matches!(result, Err(DeviceError::Invite)) {
        app.attempts.undo(guesser);
    }
    Ok(Json(result?))
}

#[derive(Deserialize)]
struct PollQuery {
    revision: i64,
    agent_version: String,
    /// The commands the agent works on, separated by commas.
    #[serde(default)]
    working: String,
    /// What the agent can do that older ones cannot, separated by commas.
    #[serde(default)]
    features: String,
    /// The system the agent was built for; older ones do not say it.
    #[serde(default)]
    target: String,
}

/// Held open until there is something to say.
async fn poll(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    query: Result<Query<PollQuery>, QueryRejection>,
) -> ApiResult<Json<PollResponse>> {
    let Query(query) = query?;
    let mut working = Vec::new();
    for id in query.working.split(',').filter(|id| !id.is_empty()) {
        working.push(
            id.parse::<i64>()
                .map_err(|_| bad_request(StatusCode::BAD_REQUEST))?,
        );
    }
    app.devices
        .seen(
            device.0,
            &query.agent_version,
            &query.features,
            &query.target,
            now_ms(),
        )
        .await?;
    app.commands.sign(device.0, &working, now_ms()).await?;
    let newer = app.take_poll(device.0);
    let mut stopping = app.stopping.subscribe();
    let mut changes = app.changes.subscribe();
    let end = tokio::time::sleep(app.poll_hold);
    tokio::pin!(end);
    loop {
        changes.mark_unchanged();
        // Asks for the device each time: one removed meanwhile gets nothing any more.
        let news = app
            .jobs
            .news(&app.commands, device.0, query.revision, &working)
            .await?;
        let (config, commands) = news.ok_or(DeviceError::Token)?;
        if config.is_some() || !commands.is_empty() {
            return Ok(Json(PollResponse { config, commands }));
        }
        tokio::select! {
            changed = changes.changed() => if changed.is_ok() { continue },
            () = &mut end => {}
            () = newer.notified() => {}
            _ = async { stopping.wait_for(|stop| *stop).await.is_ok() } => {}
        }
        return Ok(Json(PollResponse::default()));
    }
}

/// Somebody at the device paused its backups or goes on.
async fn pause(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    Body(change): Body<DevicePause>,
) -> ApiResult<StatusCode> {
    app.devices
        .pause_from_device(device.0, change, now_ms())
        .await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

async fn command_result(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    request: Request,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    // Up to a thousand warnings with long paths, so it is an upload as well.
    let (bytes, _place) = upload(&app, device, request, MAX_PAGE_BYTES).await?;
    app.commands
        .answer(device.0, id, parse(bytes).await?, now_ms())
        .await?;
    app.restores.forget(device.0);
    // The end of a restore may turn jobs on.
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct PageQuery {
    pub(super) page: u32,
}

/// What a trial is read with. Without the header there are none, as for every other restore.
fn tickets(headers: &HeaderMap) -> Vec<ReadTicket> {
    let value = headers.get(READ_TICKETS_HEADER);
    let value = value.and_then(|value| value.to_str().ok());
    value.map(ReadTicket::split).unwrap_or_default()
}

/// The next part of the file list for a restore.
async fn restore_entries(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let (id, page, tickets) = (path?.0, query?.0.page, tickets(&headers));
    let place = room(&app, device.0, PAGE_ROOM).await?;
    let answer = app
        .restores
        .entries(&app.store, &app.commands, device.0, id, page, &tickets);
    page_answer(&app, reader(&app, device), answer.await?, place).await
}

/// The files a run may take over from an earlier one without reading them again.
async fn earlier_files(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<(i64, i64)>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let ((run, earlier), page) = (path?.0, query?.0.page);
    let of = RunOf {
        device: device.0,
        run,
    };
    let place = room(&app, device.0, PAGE_ROOM).await?;
    let (entries, next_page) = app.store.earlier_files(of, earlier, page).await?;
    let answer = EntryPageResponse {
        page,
        entries,
        next_page,
    };
    page_answer(&app, reader(&app, device), answer, place).await
}

/// One page of the block list of the image a restore writes back.
async fn restore_image_page(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let (id, page) = (path?.0, query?.0.page);
    let place = room(&app, device.0, PAGE_ROOM).await?;
    let answer = app
        .restores
        .image_page(&app.store, &app.commands, device.0, id, page);
    page_answer(&app, reader(&app, device), answer.await?, place).await
}

pub(super) async fn page_answer<T: serde::Serialize + Send + 'static>(
    app: &App,
    reader: Reader,
    answer: T,
    place: impl Send + 'static,
) -> ApiResult<Response> {
    // Not on the async threads: a large page takes a while.
    let json = tokio::task::spawn_blocking(move || serde_json::to_vec(&answer).ok());
    let json = json.await.ok().flatten().ok_or_else(stopping)?;
    let kind = [(header::CONTENT_TYPE, "application/json")];
    Ok((kind, held(app, reader, json, place)).into_response())
}

/// An answer is sent in pieces of this size, so its time limit is looked at while it goes out.
const ANSWER_PIECE_BYTES: usize = 64 * 1024;

/// An answer that keeps its place in memory until its last byte is sent, or whoever reads it too
/// slowly is cut off: below the pace by the connection, otherwise once the time a client at the
/// pace needs has passed (`Paces::answer_time`).
pub(super) fn held(
    app: &App,
    reader: Reader,
    bytes: Vec<u8>,
    place: impl Send + 'static,
) -> AnswerBody {
    let time = app.paces.answer_time(bytes.len() as u64);
    AnswerBody::new(Held {
        rest: bytes_with(bytes, place),
        until: Instant::now() + time,
        reader,
    })
}

/// Whose answer it is, and where it is said who may not ask any more.
pub(super) struct Reader {
    pub(super) id: i64,
    pub(super) gone: watch::Receiver<HashSet<i64>>,
}

fn reader(app: &App, device: DeviceId) -> Reader {
    Reader {
        id: device.0,
        gone: app.gone.subscribe(),
    }
}

struct Held {
    rest: Bytes,
    until: Instant,
    reader: Reader,
}

impl HttpBody for Held {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        if self.rest.is_empty() {
            return Poll::Ready(None);
        }
        // Files of a backup are none of its business any more either.
        let gone = self.reader.gone.borrow().contains(&self.reader.id);
        if gone || Instant::now() >= self.until {
            // Breaks the connection off: the client must not take what came as the whole answer.
            self.rest = Bytes::new();
            return Poll::Ready(Some(Err(std::io::ErrorKind::TimedOut.into())));
        }
        let piece = self.rest.len().min(ANSWER_PIECE_BYTES);
        let piece = self.rest.split_to(piece);
        Poll::Ready(Some(Ok(Frame::data(piece))))
    }

    fn is_end_stream(&self) -> bool {
        self.rest.is_empty()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.rest.len() as u64)
    }
}

async fn restore_chunk(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<(i64, ChunkId)>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
    headers: HeaderMap,
) -> ApiResult<AnswerBody> {
    let ((id, chunk), page, tickets) = (path?.0, query?.0.page, tickets(&headers));
    let place = room(&app, device.0, u64::from(MAX_CHUNK_BYTES)).await?;
    let answer = app.restores.chunk(
        &app.store,
        &app.commands,
        device.0,
        id,
        page,
        chunk,
        &tickets,
    );
    Ok(held(&app, reader(&app, device), answer.await?, place))
}

/// What a trial asks of the device before it gives anything out.
async fn proof_request(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<ProofRequest>> {
    let id = path?.0;
    let _place = room(&app, device.0, PAGE_ROOM).await?;
    let request = app.commands.proof_request(&app.store, device.0, id);
    Ok(Json(request.await?))
}

async fn check_proof(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    Body(proof): Body<FileProof>,
) -> ApiResult<Json<ProofAnswer>> {
    let id = path?.0;
    // For the chunk it reads to compare.
    let _place = room(&app, device.0, u64::from(MAX_CHUNK_BYTES)).await?;
    let answer = app.commands.check_proof(&app.store, device.0, id, &proof);
    Ok(Json(answer.await?))
}

async fn start_run(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    Body(request): Body<StartRun>,
) -> ApiResult<Json<StartedRun>> {
    let new = NewRun {
        device: device.0,
        job: request.job_id,
        kind: app
            .jobs
            .kind_of_run(device.0, request.job_id, request.kind)
            .await?,
        trigger: request.trigger,
    };
    Ok(Json(app.store.start_run(new, request.after).await?))
}

/// The run a path names, of the device that asks.
fn run_of(device: DeviceId, path: Result<Path<i64>, PathRejection>) -> ApiResult<RunOf> {
    Ok(RunOf {
        device: device.0,
        run: path?.0,
    })
}

async fn progress(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    Body(progress): Body<Progress>,
) -> ApiResult<Json<ProgressResponse>> {
    let of = run_of(device, path)?;
    let cancel = app
        .store
        .progress(of, &progress.stats, progress.held)
        .await?;
    app.heard(of, progress.current_path, progress.expected);
    Ok(Json(ProgressResponse { cancel }))
}

/// A page of a check before deleting. 404 once nobody waits for it, which ends the check.
async fn listing(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    Body(page): Body<CoverPage>,
) -> ApiResult<StatusCode> {
    let pages = app.commands.listing(device.0, path?.0);
    let pages = pages.ok_or(JobsError::Unknown)?;
    pages.send(page).await.map_err(|_| JobsError::Unknown)?;
    Ok(StatusCode::NO_CONTENT)
}

/// How far a restore is. The answer is 409 `over` once the command is answered or withdrawn, which
/// is also how the agent learns that the admin withdrew it.
async fn restore_progress(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    headers: HeaderMap,
    Body(count): Body<RestoreCount>,
) -> ApiResult<StatusCode> {
    let (id, tickets) = (path?.0, tickets(&headers));
    let opened = app.commands.opened(device.0, id, &tickets).await?;
    let counting = app.restores.note(device.0, id, count, now_ms());
    // Withdrawn or answered while this was noted: nothing of it may stay in memory.
    if let Err(error) = app.commands.opened(device.0, id, &tickets).await {
        app.restores.forget_command(id);
        return Err(error.into());
    }
    // The size of an image is its own, and the agent says how far it is in bytes.
    if let (true, Opened::Files(order)) = (counting, opened) {
        tokio::spawn(async move { app.restores.count(&app.store, id, &order).await });
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn missing_chunks(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    Body(query): Body<ChunkQuery>,
) -> ApiResult<Json<MissingChunks>> {
    if query.ids.len() > MAX_CHUNK_QUERY {
        return Err(bad_request(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let of = RunOf {
        device: device.0,
        run: query.run_id,
    };
    Ok(Json(MissingChunks {
        ids: app.store.missing_chunks(of, query.ids).await?,
    }))
}

#[derive(Deserialize)]
struct ChunkRun {
    run_id: i64,
}

async fn put_chunk(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<ChunkId>, PathRejection>,
    query: Result<Query<ChunkRun>, QueryRejection>,
    request: Request,
) -> ApiResult<StatusCode> {
    let of = RunOf {
        device: device.0,
        run: query?.0.run_id,
    };
    let id = path?.0;
    app.store.check_running(of).await?;
    let (bytes, _place) = upload(&app, device, request, MAX_CHUNK_BYTES as usize).await?;
    app.store.put_chunk(of, id, bytes.into()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn put_page(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    request: Request,
) -> ApiResult<StatusCode> {
    let of = run_of(device, path)?;
    // Before the body: without a run nothing of it is worth the memory.
    app.store.check_running(of).await?;
    let (bytes, _place) = upload(&app, device, request, MAX_PAGE_BYTES).await?;
    let page: EntryPage = parse(bytes).await?;
    app.store.put_page(of, page.page, page.entries).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A page of the block list of an image, after the chunks it names.
async fn put_image_page(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    request: Request,
) -> ApiResult<StatusCode> {
    let of = run_of(device, path)?;
    app.store.check_running(of).await?;
    let (bytes, _place) = upload(&app, device, request, MAX_PAGE_BYTES).await?;
    let page: ImagePage = parse(bytes).await?;
    app.store.put_image_page(of, page).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Up to a thousand warnings with long paths, so it is an upload as well.
async fn finish(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    request: Request,
) -> ApiResult<StatusCode> {
    let of = run_of(device, path)?;
    let (bytes, _place) = upload(&app, device, request, MAX_PAGE_BYTES).await?;
    app.store.finish_run(of, parse(bytes).await?).await?;
    app.forget_run(of);
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn stopping() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "stopping",
        "the server is stopping",
    )
}

/// Waits for room in memory for the bytes of a device.
pub(super) async fn room(app: &App, device: i64, bytes: u64) -> ApiResult<impl Send + use<>> {
    let place = app.bodies.place(device, bytes).await;
    place.ok_or_else(stopping)
}

/// Reads a body once there is a place for it in memory. The place is kept until the caller drops
/// it. A device that sends slower than the pace loses it: large bodies have to come faster, as
/// there is only one place for them.
async fn upload(
    app: &App,
    device: DeviceId,
    request: Request,
    limit: usize,
) -> ApiResult<(Bytes, impl Send)> {
    // Without a length nobody knows how much memory it takes.
    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.parse::<u64>().ok())
        .ok_or_else(|| bad_request(StatusCode::LENGTH_REQUIRED))?;
    if length > limit as u64 {
        return Err(bad_request(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let place = room(app, device.0, length).await?;
    let pace = Pace::new(app.paces.patience, app.paces.upload_rate(length));
    // At most `limit`, checked above.
    let length = usize::try_from(length).unwrap_or(limit);
    let bytes = read_body(request.into_body(), length, pace).await?;
    Ok((bytes, place))
}

/// The body, which must be `length` bytes long and come at the pace.
async fn read_body(mut body: axum::body::Body, length: usize, mut pace: Pace) -> ApiResult<Bytes> {
    let mut bytes = Vec::with_capacity(length);
    loop {
        let begin = Instant::now();
        let next = std::future::poll_fn(|context| Pin::new(&mut body).poll_frame(context));
        let frame = tokio::time::timeout(pace.left(), next)
            .await
            .map_err(|_| too_slow())?;
        let Some(frame) = frame else {
            break;
        };
        let frame = frame.map_err(|_| bad_request(StatusCode::BAD_REQUEST))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if bytes.len() + data.len() > length {
            return Err(bad_request(StatusCode::BAD_REQUEST));
        }
        bytes.extend_from_slice(&data);
        pace.moved(begin.elapsed(), data.len());
    }
    if bytes.len() != length {
        return Err(bad_request(StatusCode::BAD_REQUEST));
    }
    Ok(bytes.into())
}

/// How long a request of the uploads may take: its body at the pace, and at least the usual time.
pub(super) fn upload_time(app: &App, request: &Request) -> Duration {
    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.parse::<u64>().ok())
        .unwrap_or(0);
    app.paces.upload_time(length)
}

fn too_slow() -> ApiError {
    ApiError::new(
        StatusCode::REQUEST_TIMEOUT,
        "timeout",
        "the body came too slowly",
    )
}

/// Not on the async threads: a large page takes a while.
async fn parse<T: DeserializeOwned + Send + 'static>(bytes: Bytes) -> ApiResult<T> {
    tokio::task::spawn_blocking(move || serde_json::from_slice(&bytes).ok())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| bad_request(StatusCode::UNPROCESSABLE_ENTITY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_keeps_its_place_until_its_last_part_is_gone() {
        let place = Arc::new(());
        let mut answer = bytes_with(vec![1, 2, 3], place.clone());
        let sending = answer.split_to(2);
        drop(answer);
        assert_eq!((&sending[..], Arc::strong_count(&place)), (&[1, 2][..], 2));
        drop(sending);
        assert_eq!(Arc::strong_count(&place), 1);
    }

    async fn next(body: &mut Held) -> Option<Result<Frame<Bytes>, std::io::Error>> {
        std::future::poll_fn(|context| Pin::new(&mut *body).poll_frame(context)).await
    }

    #[tokio::test]
    async fn an_answer_goes_in_pieces_and_breaks_off_once_its_time_is_up() {
        let mut body = Held {
            rest: Bytes::from(vec![7; 3 * ANSWER_PIECE_BYTES]),
            until: Instant::now() + Duration::from_millis(200),
            reader: Reader {
                id: 1,
                gone: watch::Sender::default().subscribe(),
            },
        };
        let first = next(&mut body).await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(first.len(), ANSWER_PIECE_BYTES);
        assert_eq!(
            body.size_hint().exact(),
            Some(2 * ANSWER_PIECE_BYTES as u64)
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(next(&mut body).await.unwrap().is_err());
        assert!(next(&mut body).await.is_none());
    }

    /// Frames as a client sends them, at its own speed.
    struct Sent(tokio::sync::mpsc::Receiver<Bytes>);

    impl HttpBody for Sent {
        type Data = Bytes;
        type Error = std::io::Error;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            context: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
            self.0
                .poll_recv(context)
                .map(|bytes| bytes.map(|bytes| Ok(Frame::data(bytes))))
        }
    }

    /// `pieces` of `bytes` each, one every `every`.
    fn sending(pieces: usize, bytes: usize, every: Duration) -> axum::body::Body {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        tokio::spawn(async move {
            for _ in 0..pieces {
                tokio::time::sleep(every).await;
                if sender.send(Bytes::from(vec![1; bytes])).await.is_err() {
                    return;
                }
            }
        });
        axum::body::Body::new(Sent(receiver))
    }

    #[tokio::test]
    async fn a_body_has_to_come_at_the_pace() {
        let patience = Duration::from_millis(300);
        let every = Duration::from_millis(30);
        // 1000 bytes per second against a pace of 500.
        let steady = sending(10, 30, every);
        let read = read_body(steady, 300, Pace::new(patience, 500)).await;
        assert_eq!(read.unwrap().len(), 300);
        // A byte every 30 ms: never silent for long, yet far below the pace.
        let trickle = sending(100, 1, every);
        let begin = Instant::now();
        let read = read_body(trickle, 100, Pace::new(patience, 500)).await;
        assert_eq!(read.unwrap_err().into_response().status(), 408);
        assert!(begin.elapsed() < Duration::from_secs(2));
        // Shorter than it said.
        let short = sending(1, 10, Duration::ZERO);
        let read = read_body(short, 20, Pace::new(patience, 500)).await;
        assert_eq!(read.unwrap_err().into_response().status(), 400);
    }
}
