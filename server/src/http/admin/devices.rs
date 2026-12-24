//! The devices, their folders, limits and invites.

use std::sync::Arc;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use hangar_backup_protocol::admin::{
    BrowseRequest, BrowseResponse, CommandStatus, Device, DeviceName, Enrollment,
};
use hangar_backup_protocol::agent::{BrowseEntry, DeviceLimits};
use hangar_backup_protocol::ease::{
    HiddenSuggestions, PauseRequest, QuotaRequest, Suggestions, WakeRequest,
};
use hangar_backup_protocol::watch::{FileVersions, HookList};
use hangar_backup_protocol::{validate_address, Invite};
use serde::Deserialize;

use crate::admin::{AdminSession, Session};
use crate::app::{App, Browsed};
use crate::clock::now_ms;
use crate::http::error::{ApiError, ApiResult};
use crate::http::Body;

pub(super) async fn devices(
    session: Session,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Vec<Device>>> {
    Ok(Json(app.devices(session.person(), now_ms()).await?))
}

pub(super) async fn rename_device(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<DeviceName>,
) -> ApiResult<StatusCode> {
    app.devices.rename(path?.0, &request.name).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_device(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let device = path?.0;
    app.devices.remove(device).await?;
    app.forget_device(device);
    // It must not return with a lost database. The next round tries again.
    if let Err(error) = app.store.drop_gone().await {
        eprintln!("error: removing the manifests of device {device}: {error}");
    }
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

/// Ends the access of a device for good; its backups stay.
pub(super) async fn detach(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let device = path?.0;
    app.detach(device, now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What lies in a folder of the device, for choosing what to back up or where to restore to.
pub(super) async fn browse(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<BrowseRequest>,
) -> ApiResult<Json<BrowseResponse>> {
    let (entries, more) = browsed(app.browse(path?.0, request.path).await?)?;
    Ok(Json(BrowseResponse { entries, more }))
}

fn browsed(answer: Browsed) -> ApiResult<(Vec<BrowseEntry>, bool)> {
    match answer {
        Browsed::Folder(entries, more) => Ok((entries, more)),
        Browsed::Refused => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_listed",
            "the device cannot list this folder",
        )),
        Browsed::Silent => Err(silent()),
    }
}

pub(super) fn silent() -> ApiError {
    ApiError::new(
        StatusCode::GATEWAY_TIMEOUT,
        "silent",
        "the device does not answer",
    )
}

/// What the device said last is worth a backup.
pub(super) async fn suggestions(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Suggestions>> {
    Ok(Json(app.commands.suggestions(path?.0).await?))
}

pub(super) async fn ask_folders(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Suggestions>> {
    let said = app.ask_folders(path?.0).await?;
    said.map(Json).ok_or_else(silent)
}

pub(super) async fn hide_folders(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(hidden): Body<HiddenSuggestions>,
) -> ApiResult<StatusCode> {
    app.commands.hide(path?.0, &hidden).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The programs in the hook folder of the device, for choosing one.
pub(super) async fn hooks(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<HookList>> {
    let mut entries = browsed(app.hooks(path?.0).await?)?.0.into_iter();
    Ok(Json(HookList {
        folder: entries.next().map(|folder| folder.path).unwrap_or_default(),
        names: entries.map(|entry| entry.name).collect(),
    }))
}

pub(super) async fn set_limits(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(limits): Body<DeviceLimits>,
) -> ApiResult<StatusCode> {
    app.devices.set_limits(path?.0, &limits).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

/// Pauses the backups of the device.
pub(super) async fn pause(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<PauseRequest>,
) -> ApiResult<StatusCode> {
    set_pause(&app, path?.0, Some(request)).await
}

pub(super) async fn go_on(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    set_pause(&app, path?.0, None).await
}

async fn set_pause(app: &App, device: i64, request: Option<PauseRequest>) -> ApiResult<StatusCode> {
    app.devices.set_pause(device, request, now_ms()).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn set_wake(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<WakeRequest>,
) -> ApiResult<StatusCode> {
    app.devices.set_wake(path?.0, request.wake).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn set_quota(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<QuotaRequest>,
) -> ApiResult<StatusCode> {
    app.devices.set_quota(path?.0, request.bytes).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Orders the newer agent the server has for the device.
pub(super) async fn update(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<CommandStatus>> {
    let status = app.order_update(path?.0, now_ms()).await?;
    app.changes.send_replace(());
    Ok(Json(status))
}

#[derive(Deserialize)]
pub(super) struct VersionsQuery {
    path: String,
}

pub(super) async fn versions(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<VersionsQuery>, QueryRejection>,
) -> ApiResult<Json<FileVersions>> {
    Ok(Json(
        app.store
            .versions(session.person(), path?.0, &query?.path)
            .await?,
    ))
}

pub(super) async fn invite(
    _: AdminSession,
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> ApiResult<Json<Enrollment>> {
    let address = address(&app, &headers)?;
    let (code, expires_ms) = app.devices.invite(now_ms()).await?;
    let invite = Invite {
        address,
        code: code.to_string(),
        fingerprint: app.fingerprint,
    };
    Ok(Json(Enrollment {
        invite: invite.to_string(),
        expires_at: expires_ms / 1000,
    }))
}

/// Where the device finds the server: the set address, or the one the admin's browser used.
fn address(app: &App, headers: &HeaderMap) -> ApiResult<String> {
    if let Some(url) = &app.public_url {
        return Ok(url.clone());
    }
    let scheme = if app.tls { "https" } else { "http" };
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok());
    let address = format!("{scheme}://{}", host.unwrap_or_default());
    validate_address(&address).map_err(|_| {
        ApiError::new(
            StatusCode::CONFLICT,
            "address",
            "set HANGAR_BACKUP_PUBLIC_URL to the https:// address of this server",
        )
    })?;
    Ok(address)
}
