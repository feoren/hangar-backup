//! `/agent/v1`: the agents.

use std::sync::Arc;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Extension, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hangar_backup_protocol::agent::{AgentConfig, EnrollRequest, EnrollResponse, PollResponse};
use hangar_backup_protocol::{PROTOCOL_HEADER, PROTOCOL_VERSION};
use serde::Deserialize;

use super::error::{ApiError, ApiResult};
use super::{Body, Client};
use crate::app::App;
use crate::clock::now_ms;
use crate::devices::DeviceError;

/// The device a request comes from. Only [`require_token`] makes one.
#[derive(Debug, Clone, Copy)]
struct DeviceId(i64);

pub fn router(app: &Arc<App>) -> Router<Arc<App>> {
    let with_token = Router::new()
        .route("/poll", get(poll))
        .route_layer(from_fn_with_state(app.clone(), require_token));
    Router::new()
        .route("/enroll", post(enroll))
        .merge(with_token)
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

/// Held open until there is something to say. There are no jobs and commands yet, so the empty
/// configuration has revision 0 and the rest is silence.
async fn poll(
    State(app): State<Arc<App>>,
    Extension(device): Extension<DeviceId>,
    query: Result<Query<PollQuery>, QueryRejection>,
) -> ApiResult<Json<PollResponse>> {
    let Query(query) = query?;
    app.devices
        .seen(device.0, &query.agent_version, now_ms())
        .await?;
    let config = AgentConfig::default();
    if query.revision != config.revision {
        return Ok(Json(PollResponse {
            config: Some(config),
            commands: Vec::new(),
        }));
    }
    let mut stopping = app.stopping.subscribe();
    // Whichever comes first; the answer is the same.
    let _ = tokio::time::timeout(app.poll_hold, stopping.wait_for(|stop| *stop)).await;
    Ok(Json(PollResponse::default()))
}
