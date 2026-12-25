//! Links to a file of a backup, as the admin makes and ends them.

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use hangar_backup_protocol::share::{NewShare, Share, ShareRequest};

use crate::admin::AdminSession;
use crate::app::App;
use crate::clock::now_ms;
use crate::http::error::ApiResult;
use crate::http::Body;

pub(super) async fn create(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<ShareRequest>,
) -> ApiResult<Json<NewShare>> {
    let share = app.shares.create(&app.store, path?.0, request, now_ms());
    Ok(Json(share.await?))
}

pub(super) async fn list(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Vec<Share>>> {
    Ok(Json(app.shares.list(now_ms()).await?))
}

pub(super) async fn end(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.shares.end(path?.0, now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}
