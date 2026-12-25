//! A backup to take along as one encrypted file. Closed to members.

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Version};
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::upkeep::{ExportRequest, ExportTicket};
use zeroize::Zeroizing;

use super::cookies::session_tokens;
use crate::admin::{AdminError, AdminSession};
use crate::app::App;
use crate::archive::{Order, Told};
use crate::clock::now_ms;
use crate::http::download::set_headers;
use crate::http::error::ApiResult;
use crate::http::reading::{Continues as _, Reading};
use crate::http::{zip, Body};

/// Everything that would refuse the file is said here, where the page can still tell it.
pub(super) async fn prepare(
    session: AdminSession,
    version: Version,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<ExportRequest>,
) -> ApiResult<Json<ExportTicket>> {
    let session = session.session();
    let password = Zeroizing::new(request.password);
    zip::needs_chunks(version)?;
    zip::has_place(&app, session.person())?;
    let order = Order {
        snapshot: path?.0,
        folder: request.path,
        offset_minutes: request.offset_minutes,
        told: Told::Whole,
    };
    let name = zip::check(&app, &order).await?;
    let prepared = app
        .exports
        .prepare(session, order, name, password, now_ms());
    Ok(Json(prepared.await?))
}

/// The browser loads it by itself: with the cookie of the session, and with the ticket instead of the
/// secret of the page.
pub(super) async fn load(
    version: Version,
    State(app): State<Arc<App>>,
    path: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let ticket = Zeroizing::new(path?.0);
    let export = app.exports.redeem(&ticket, now_ms());
    let export = export.ok_or(AdminError::SignedOut)?;
    let tokens = session_tokens(&app, &headers);
    let session = app.admin.ticketed(export.session, &tokens, now_ms());
    let session = session.await?;
    zip::needs_chunks(version)?;
    let place = zip::place(&app, session.person())?;
    let reading = Reading {
        session,
        snapshot: export.order.snapshot,
    };
    reading.go_on(&app).await?;
    zip::check(&app, &export.order).await?;
    app.exports.note(&export, now_ms()).await?;
    let file_name = export.file_name();
    let sealer = Some(export.sealer);
    let mut response = zip::begin(app, reading, export.order, &export.name, place, sealer);
    set_headers(&mut response, &file_name);
    Ok(response)
}
