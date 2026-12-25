//! What lies in folders of a device right now: its size, and whether all of it is backed up.

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use hangar_backup_protocol::measure::{CoverAnswer, CoverRequest, MeasureAnswer, MeasureRequest};

use super::devices::silent;
use crate::admin::AdminSession;
use crate::app::App;
use crate::http::error::{ApiError, ApiResult};
use crate::http::Body;
use crate::measure::{Asked, MeasureError};

fn answered<T>(asked: Result<Asked<T>, MeasureError>) -> ApiResult<Json<T>> {
    match asked {
        Ok(Asked::Answered(answer)) => Ok(Json(answer)),
        Ok(Asked::Refused) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_listed",
            "the device cannot look into this folder",
        )),
        Ok(Asked::Silent) => Err(silent()),
        Err(MeasureError::Jobs(error)) => Err(error.into()),
        Err(MeasureError::Store(error)) => Err(error.into()),
    }
}

pub(super) async fn measure(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<MeasureRequest>,
) -> ApiResult<Json<MeasureAnswer>> {
    answered(app.measure_folders(path?.0, request).await)
}

pub(super) async fn cover(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<CoverRequest>,
) -> ApiResult<Json<CoverAnswer>> {
    answered(app.cover(path?.0, request.path).await)
}
