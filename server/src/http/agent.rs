//! `/agent/v1`: the agents.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use hangar_backup_protocol::agent::{
    ChunkQuery, CommandResult, EnrollRequest, EnrollResponse, EntryPage, MissingChunks,
    PollResponse, Progress, ProgressResponse, StartRun, StartedRun, MAX_CHUNK_QUERY,
    MAX_PAGE_BYTES,
};
use hangar_backup_protocol::{ChunkId, MAX_CHUNK_BYTES, PROTOCOL_HEADER, PROTOCOL_VERSION};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::error::{bad_request, ApiError, ApiResult};
use super::{Body, Client};
use crate::app::App;
use crate::clock::now_ms;
use crate::devices::DeviceError;
use crate::store::{NewRun, RunOf};

/// The device a request comes from. Only [`require_token`] makes one.
#[derive(Debug, Clone, Copy)]
struct DeviceId(i64);

pub fn router(app: &Arc<App>) -> Router<Arc<App>> {
    let with_token = Router::new()
        .route("/poll", get(poll))
        .route("/commands/{id}/result", post(command_result))
        .route("/runs", post(start_run))
        .route("/runs/{id}/progress", post(progress))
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
        .route("/runs/{id}/finish", post(finish))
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
    let id = app.devices.authenticate(token).await?;
    request.extensions_mut().insert(DeviceId(id));
    Ok(next.run(request).await)
}

async fn enroll(
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<EnrollRequest>,
) -> ApiResult<Json<EnrollResponse>> {
    app.attempts
        .begin(client.0, now_ms())
        .map_err(ApiError::too_many_attempts)?;
    let result = app.devices.enroll(&request, now_ms()).await;
    // Also after success: an invite says nothing about the password, which shares this limit.
    if !matches!(result, Err(DeviceError::Invite)) {
        app.attempts.undo(client.0);
    }
    Ok(Json(result?))
}

#[derive(Deserialize)]
struct PollQuery {
    revision: i64,
    agent_version: String,
}

/// Held open until there is something to say.
async fn poll(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    query: Result<Query<PollQuery>, QueryRejection>,
) -> ApiResult<Json<PollResponse>> {
    let Query(query) = query?;
    app.devices
        .seen(device.0, &query.agent_version, now_ms())
        .await?;
    let newer = app.take_poll(device.0);
    let mut stopping = app.stopping.subscribe();
    let mut changes = app.changes.subscribe();
    let end = tokio::time::sleep(app.poll_hold);
    tokio::pin!(end);
    loop {
        changes.mark_unchanged();
        // Asks for the device each time: one removed meanwhile gets nothing any more.
        let news = app.jobs.news(device.0, query.revision).await?;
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

async fn command_result(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    path: Result<Path<i64>, PathRejection>,
    Body(result): Body<CommandResult>,
) -> ApiResult<StatusCode> {
    app.jobs.answer(device.0, path?.0, &result).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn start_run(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    Body(request): Body<StartRun>,
) -> ApiResult<Json<StartedRun>> {
    let new = NewRun {
        device: device.0,
        job: request.job_id,
        kind: request.kind,
        trigger: request.trigger,
    };
    Ok(Json(app.store.start_run(new).await?))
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
    let cancel = app.store.progress(of, &progress.stats).await?;
    app.set_path(of, progress.current_path);
    Ok(Json(ProgressResponse { cancel }))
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
    app.set_path(of, None);
    Ok(StatusCode::NO_CONTENT)
}

/// Bodies above this wait for each other.
const LARGE_BODY_BYTES: u64 = 8 * 1024 * 1024;

/// Reads a body once there is a place for it in memory. The place is kept until the caller drops
/// it.
async fn upload(
    app: &App,
    device: DeviceId,
    request: Request,
    limit: usize,
) -> ApiResult<(Bytes, impl Send)> {
    let stopping = || {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "stopping",
            "the server is stopping",
        )
    };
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
    let place = app.bodies.place(device.0).await.ok_or_else(stopping)?;
    let large = match length > LARGE_BODY_BYTES {
        true => {
            let large = app.bodies.large.clone().acquire_owned().await;
            Some(large.map_err(|_| stopping())?)
        }
        false => None,
    };
    let bytes = axum::body::to_bytes(request.into_body(), limit)
        .await
        .map_err(|_| bad_request(StatusCode::BAD_REQUEST))?;
    Ok((bytes, (place, large)))
}

/// Not on the async threads: a large page takes a while.
async fn parse<T: DeserializeOwned + Send + 'static>(bytes: Bytes) -> ApiResult<T> {
    tokio::task::spawn_blocking(move || serde_json::from_slice(&bytes).ok())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| bad_request(StatusCode::UNPROCESSABLE_ENTITY))
}
