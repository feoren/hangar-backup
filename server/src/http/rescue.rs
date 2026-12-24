//! `/api/v1/rescue`: the boot stick. It has no cookie, only the token its code opened, so another
//! website can do nothing in its name and none of these routes asks for `x-hangar-backup`.

use std::sync::Arc;

use axum::body::Body as AnswerBody;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{from_fn_with_state, Next};
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use hangar_backup_protocol::disk::{
    RescueImages, RescueResult, RescueSession, RescueSessionRequest,
};
use hangar_backup_protocol::{ChunkId, MAX_CHUNK_BYTES};
use zeroize::Zeroizing;

use super::agent::{held, page_answer, room, PageQuery, Reader};
use super::error::{ApiError, ApiResult};
use super::{Body, Client};
use crate::app::{App, PAGE_ROOM};
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::rescue::{RescueError, Stick};

pub fn router(app: &Arc<App>) -> Router<Arc<App>> {
    let with_token = Router::new()
        .route("/session", delete(leave))
        .route("/images", get(images))
        .route("/images/{snapshot}/result", post(result))
        .route_layer(from_fn_with_state(app.clone(), require_stick));
    Router::new()
        .route("/session", post(begin))
        .merge(with_token)
}

/// Routes with large answers, with a deadline of their own.
pub fn reading(app: &Arc<App>) -> Router<Arc<App>> {
    Router::new()
        .route("/images/{snapshot}/blocks", get(blocks))
        .route("/images/{snapshot}/chunks/{chunk}", get(chunk))
        .route_layer(from_fn_with_state(app.clone(), require_stick))
}

async fn require_stick(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or(RescueError::Token)?;
    // Before it is let in, so that nothing is missed.
    let mut ended = app.rescue.ended.subscribe();
    let stick = app.rescue.authenticate(token, now_ms()).await?;
    request.extensions_mut().insert(stick);
    tokio::select! {
        biased;
        Ok(_) = ended.wait_for(|ended| ended.contains(&stick.session)) => {
            Err(RescueError::Token.into())
        }
        answer = next.run(request) => Ok(answer),
    }
}

/// Takes the code. A right one always gets through: whoever guesses must not keep a stick out that
/// stands in front of a dead computer. The code is 80 random bits, which no pace makes guessable; the
/// count of the wrong ones, apart from that of the passwords, tells a guesser to stop.
async fn begin(
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<RescueSessionRequest>,
) -> ApiResult<Json<RescueSession>> {
    let code = Zeroizing::new(request.code);
    let result = app.rescue.begin(&code, client.0, now_ms()).await;
    if let Err(RescueError::Code) = result {
        app.rescue_attempts
            .begin(Guesser::Address(client.0), now_ms())
            .map_err(ApiError::too_many_attempts)?;
    }
    Ok(Json(result?))
}

async fn images(
    State(app): State<Arc<App>>,
    Extension(stick): Extension<Stick>,
) -> ApiResult<Json<RescueImages>> {
    Ok(Json(app.rescue.images(&app.store, stick).await?))
}

async fn leave(
    State(app): State<Arc<App>>,
    Extension(stick): Extension<Stick>,
) -> ApiResult<StatusCode> {
    app.rescue.leave(&app.commands, stick, now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn blocks(
    State(app): State<Arc<App>>,
    Extension(stick): Extension<Stick>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let (snapshot, page) = (path?.0, query?.0.page);
    let place = room(&app, stick.device, PAGE_ROOM).await?;
    let answer = app
        .rescue
        .page(&app.store, &app.commands, stick, snapshot, page, now_ms());
    let answer = answer.await?;
    page_answer(&app, reader(&app, stick), answer, place).await
}

async fn chunk(
    State(app): State<Arc<App>>,
    Extension(stick): Extension<Stick>,
    path: Result<Path<(i64, ChunkId)>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<AnswerBody> {
    let ((snapshot, id), page) = (path?.0, query?.0.page);
    let place = room(&app, stick.device, u64::from(MAX_CHUNK_BYTES)).await?;
    let answer = app.rescue.chunk(
        &app.store,
        &app.commands,
        stick,
        snapshot,
        page,
        id,
        now_ms(),
    );
    let answer = answer.await?;
    Ok(held(&app, reader(&app, stick), answer, place))
}

fn reader(app: &App, stick: Stick) -> Reader {
    Reader {
        id: stick.session,
        gone: app.rescue.ended.subscribe(),
    }
}

async fn result(
    State(app): State<Arc<App>>,
    Extension(stick): Extension<Stick>,
    path: Result<Path<i64>, PathRejection>,
    Body(result): Body<RescueResult>,
) -> ApiResult<StatusCode> {
    let done = app
        .rescue
        .result(&app.commands, stick, path?.0, result, now_ms());
    done.await?;
    Ok(StatusCode::NO_CONTENT)
}
