//! The emergency drill, warnings of silent gaps, news of the server's version and how computers look.

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::upkeep::{
    DeviceLook, DrillDone, DrillKey, DrillSettings, DrillStatus, ServerUpdate, ServerUpdateSettings,
};
use zeroize::Zeroizing;

use crate::admin::AdminSession;
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::drill::Seen;
use crate::http::error::{ApiError, ApiResult};
use crate::http::{Body, Client};
use crate::person::Person;

pub(super) async fn drill(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<DrillStatus>> {
    Ok(Json(app.drill.status(now_ms()).await?))
}

pub(super) async fn save_drill(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(request): Body<DrillSettings>,
) -> ApiResult<Json<DrillStatus>> {
    app.drill.save(request, now_ms()).await?;
    Ok(Json(app.drill.status(now_ms()).await?))
}

pub(super) async fn drill_step(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(request): Body<DrillDone>,
) -> ApiResult<Json<DrillStatus>> {
    let seen = Seen {
        copy: app.copy.status(&app.store).await?,
        restores: app.commands.restores(Person::Admin).await?,
    };
    app.drill.step(request, seen, now_ms()).await?;
    Ok(Json(app.drill.status(now_ms()).await?))
}

/// The key is compared and forgotten. It is in no log and no error.
pub(super) async fn drill_key(
    _: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<DrillKey>,
) -> ApiResult<Json<DrillStatus>> {
    let key = Zeroizing::new(request.recovery_key);
    let guesser = Guesser::Address(client.0);
    let begun = app.drill.attempts.begin(guesser, now_ms());
    begun.map_err(ApiError::too_many_attempts)?;
    let is_right = app.store.is_recovery_key(&key);
    if is_right {
        app.drill.attempts.undo(guesser);
    }
    app.drill.key(is_right, now_ms()).await?;
    Ok(Json(app.drill.status(now_ms()).await?))
}

pub(super) async fn dismiss_concern(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    if let Some(job) = app.store.dismiss_concern(path?.0).await? {
        let deed = Deed::AlarmDismissed;
        app.activity.done(deed, Some(&job), now_ms()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn server_update(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<ServerUpdate>> {
    Ok(Json(app.server_update.status().await?))
}

pub(super) async fn save_server_update(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(request): Body<ServerUpdateSettings>,
) -> ApiResult<Json<ServerUpdate>> {
    app.server_update.save(request.looks).await?;
    Ok(Json(app.server_update.status().await?))
}

pub(super) async fn set_look(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<DeviceLook>,
) -> ApiResult<StatusCode> {
    app.devices.set_look(path?.0, &request).await?;
    Ok(StatusCode::NO_CONTENT)
}
