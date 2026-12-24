//! The disks of a device, and the code for a boot stick that writes one of their images back.

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use hangar_backup_protocol::disk::{DiskList, RescueCode, RescueCodeRequest};
use zeroize::Zeroizing;

use super::devices::silent;
use super::sign_in::confirm_again;
use crate::admin::AdminSession;
use crate::app::{App, Disks};
use crate::clock::now_ms;
use crate::http::error::{ApiError, ApiResult};
use crate::http::{Body, Client};

/// Asked of the device while the admin waits.
pub(super) async fn disks(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<DiskList>> {
    match app.disks(path?.0).await? {
        Disks::Listed(list) => Ok(Json(list)),
        Disks::Refused => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_listed",
            "the device cannot list its disks",
        )),
        Disks::Silent => Err(silent()),
    }
}

/// Whoever has the code reads every image of the device, so a session alone is not enough.
pub(super) async fn make_rescue_code(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<RescueCodeRequest>,
) -> ApiResult<Json<RescueCode>> {
    let device = path?.0;
    let password = Zeroizing::new(request.password);
    // Nobody has to look for the phone in vain.
    app.rescue.require_images(device).await?;
    let code = request.code.as_deref();
    let confirmed = confirm_again(&app, session, client, &headers, password, code).await?;
    let certificate = app.fingerprint.as_ref();
    let code = app
        .rescue
        .make_code(&app.commands, &confirmed, device, certificate, now_ms());
    Ok(Json(code.await?))
}

pub(super) async fn end_rescue(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.rescue.end(&app.commands, path?.0, now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}
