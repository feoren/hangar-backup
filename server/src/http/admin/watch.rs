//! What watches over the backups: notices, check, second copy and alarms (ADR 0006).

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use hangar_backup_protocol::people::{Deed, LockRequest, LockStatus};
use hangar_backup_protocol::watch::{
    CheckSettings, CheckStatus, CopySettings, CopyStatus, NoticeSettings, NoticeTest,
};

use zeroize::Zeroizing;

use super::confirming::Confirming;
use super::sign_in::{confirm_again, confirm_with};
use crate::admin::{AdminError, AdminSession};
use crate::app::App;
use crate::clock::now_ms;
use crate::confirmed::Asked;
use crate::copy::CopyingError;
use crate::http::error::ApiResult;
use crate::http::{Body, Client};
use crate::notices::NoticeError;
use crate::store::StoreError;

pub(super) async fn notices(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<NoticeSettings>> {
    Ok(Json(app.notices.settings().await?))
}

pub(super) async fn save_notices(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(Confirming { settings, shown }): Body<Confirming<NoticeSettings>>,
) -> ApiResult<StatusCode> {
    let saved = app.notices.save_asked(settings.clone(), Asked::Session);
    match saved.await {
        Err(NoticeError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            let asked = Asked::Confirmed(&confirmed);
            app.notices.save_asked(settings, asked).await?;
        }
        answer => answer?,
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn test_notices(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(Confirming { settings, shown }): Body<Confirming<NoticeSettings>>,
) -> ApiResult<Json<NoticeTest>> {
    let try_out = |settings, asked| {
        app.notices
            .test_asked(&app.outgoing, settings, asked, now_ms())
    };
    let tested = match try_out(settings.clone(), Asked::Session).await {
        Err(NoticeError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            try_out(settings, Asked::Confirmed(&confirmed)).await
        }
        answer => answer,
    };
    Ok(Json(tested?))
}

/// Sends the report of the last 7 days now.
pub(super) async fn test_weekly(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<NoticeTest>> {
    let copy = app.copy_figure().await;
    let test = app.notices.test_weekly(&app.outgoing, copy, now_ms());
    Ok(Json(test.await?))
}

pub(super) async fn check(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<CheckStatus>> {
    Ok(Json(app.check.status(&app.store).await?))
}

pub(super) async fn save_check(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(settings): Body<CheckSettings>,
) -> ApiResult<StatusCode> {
    app.check.save(settings).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn start_check(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<StatusCode> {
    app.check.start(now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn copy(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<CopyStatus>> {
    Ok(Json(app.copy.status(&app.store).await?))
}

pub(super) async fn save_copy(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(Confirming { settings, shown }): Body<Confirming<CopySettings>>,
) -> ApiResult<StatusCode> {
    let saved = app.copy.save_asked(settings.clone(), Asked::Session);
    match saved.await {
        Err(CopyingError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            let asked = Asked::Confirmed(&confirmed);
            app.copy.save_asked(settings, asked).await?;
        }
        answer => answer?,
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn prepare_copy(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<StatusCode> {
    app.copy.prepare(&app.store, &app.outgoing).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn start_copy(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<StatusCode> {
    app.copy.start().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn dismiss_alarm(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let run = path?.0;
    let job = app.activity.open_alarm(run).await?;
    app.store.dismiss_alarm(run).await?;
    if let Some(job) = job {
        let deed = Deed::AlarmDismissed;
        app.activity.done(deed, Some(&job), now_ms()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn lock(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<LockStatus>> {
    Ok(Json(app.store.lock_status().await?))
}

pub(super) async fn set_lock(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LockRequest>,
) -> ApiResult<Json<LockStatus>> {
    let password = request.password.map(Zeroizing::new);
    match app.store.set_lock_unconfirmed(request.days).await {
        Err(StoreError::LockUnconfirmed) => {}
        answer => return Ok(Json(answer?)),
    }
    // Nobody guessed anything, so this is not counted.
    let password = password.ok_or(AdminError::WrongPassword)?;
    let code = request.code.as_deref();
    let confirmed = confirm_again(&app, session, client, &headers, password, code).await?;
    let status = app.store.set_lock_confirmed(request.days, &confirmed);
    Ok(Json(status.await?))
}

pub(super) async fn withdraw_lowering(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<StatusCode> {
    app.store.withdraw_lowering().await?;
    Ok(StatusCode::NO_CONTENT)
}
