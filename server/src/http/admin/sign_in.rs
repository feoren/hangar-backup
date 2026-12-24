//! Setting up, signing in and out, the password, the second factor and the recovery key.

use std::future::Future;
use std::sync::Arc;

use axum::extract::{Extension, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use hangar_backup_protocol::admin::{
    PasswordChange, PasswordRequest, RecoveryKey, SessionInfo, SessionState, SetupRequest,
};
use hangar_backup_protocol::watch::{
    LoginRequest, RecoveryCodes, SecondFactor, SecondFactorCode, SecondFactorSecret,
};
use zeroize::Zeroizing;

use super::cookies::{browser_cookie, cookie, cookie_values, current_session, with_cookies};
use crate::admin::{AdminError, Session};
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::http::error::{ApiError, ApiResult};
use crate::http::{Body, Client};
use crate::second_factor::FactorError;
use crate::{browsers, VERSION};

pub(super) async fn require_session(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let session = current_session(&app, request.headers()).await?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

/// Who an attempt counts for: a browser the admin signed in with before, or else the address.
async fn guesser(app: &App, headers: &HeaderMap, client: Client) -> ApiResult<Guesser> {
    // A cookie set with a longer path comes first, whoever set it: every one is looked at.
    let mut values: Vec<&str> = cookie_values(headers, browser_cookie(app)).collect();
    // Before the first sign-in after the update the browser has only the one without the prefix.
    // Its signature counts, not where it came from, so an attack during the update keeps no admin
    // out.
    if app.is_https() {
        values.extend(cookie_values(headers, browsers::COOKIE));
    }
    let known = app.admin.known_browser(&values).await?;
    Ok(known.map_or(Guesser::Address(client.0), Guesser::Browser))
}

pub(super) async fn session(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> ApiResult<Json<SessionInfo>> {
    let state = match current_session(&app, &headers).await {
        Ok(_) => SessionState::SignedIn,
        Err(AdminError::SignedOut) if app.admin.is_set_up().await? => SessionState::SignedOut,
        Err(AdminError::SignedOut) => SessionState::Setup,
        Err(error) => return Err(error.into()),
    };
    Ok(Json(SessionInfo {
        state,
        server_version: (state == SessionState::SignedIn).then(|| VERSION.to_owned()),
        recovery_key_saved: state == SessionState::SignedIn
            && app.admin.recovery_key_saved().await?,
        role: None,
        name: None,
        has_members: false,
    }))
}

/// Runs a check of a password or code under the limit for guessing. A check of the password alone
/// must not succeed while the second factor is on: success clears the count.
async fn guarded<T>(
    app: &App,
    guesser: Guesser,
    check: impl Future<Output = Result<T, AdminError>>,
) -> ApiResult<T> {
    app.attempts
        .begin(guesser, now_ms())
        .map_err(ApiError::too_many_attempts)?;
    let result = check.await;
    match result {
        Ok(_) => app.attempts.succeeded(guesser),
        // A right password without its code does not take back what was counted: whoever knows it
        // would otherwise have endless guesses at the code.
        Err(
            AdminError::WrongPassword
            | AdminError::WrongCode
            | AdminError::Factor(FactorError::CodeNeeded | FactorError::Code),
        ) => {}
        Err(_) => app.attempts.undo(guesser),
    }
    Ok(result?)
}

pub(super) async fn set_up(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<SetupRequest>,
) -> ApiResult<Response> {
    let guesser = guesser(&app, &headers, client).await?;
    let password = Zeroizing::new(request.password);
    let check = app.admin.set_up(&request.setup_code, password, now_ms());
    let token = guarded(&app, guesser, check).await?;
    with_cookies(&app, Some(&token)).await
}

pub(super) async fn log_in(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LoginRequest>,
) -> ApiResult<Response> {
    let guesser = guesser(&app, &headers, client).await?;
    let password = Zeroizing::new(request.password);
    let check = app
        .admin
        .log_in(password, request.code.as_deref(), now_ms());
    let token = guarded(&app, guesser, check).await?;
    with_cookies(&app, Some(&token)).await
}

pub(super) async fn second_factor(State(app): State<Arc<App>>) -> ApiResult<Json<SecondFactor>> {
    Ok(Json(app.admin.second_factor().await?))
}

pub(super) async fn begin_second_factor(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordRequest>,
) -> ApiResult<Json<SecondFactorSecret>> {
    let guesser = guesser(&app, &headers, client).await?;
    let password = Zeroizing::new(request.password);
    let check = app.admin.begin_second_factor(password, now_ms());
    Ok(Json(guarded(&app, guesser, check).await?))
}

pub(super) async fn confirm_second_factor(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<SecondFactorCode>,
) -> ApiResult<Json<RecoveryCodes>> {
    let guesser = guesser(&app, &headers, client).await?;
    let check = app
        .admin
        .confirm_second_factor(session, &request.code, now_ms());
    Ok(Json(guarded(&app, guesser, check).await?))
}

pub(super) async fn disable_second_factor(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LoginRequest>,
) -> ApiResult<StatusCode> {
    let guesser = guesser(&app, &headers, client).await?;
    let password = Zeroizing::new(request.password);
    let check = app
        .admin
        .disable_second_factor(password, request.code.as_deref(), now_ms());
    guarded(&app, guesser, check).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn log_out(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> ApiResult<Response> {
    app.admin.log_out(session).await?;
    let cookie = cookie(&app, "", 0)?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

pub(super) async fn change_password(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordChange>,
) -> ApiResult<Response> {
    let guesser = guesser(&app, &headers, client).await?;
    let (old, new) = (Zeroizing::new(request.old), Zeroizing::new(request.new));
    let code = request.code.as_deref();
    let check = app.admin.change_password(session, old, new, code, now_ms());
    guarded(&app, guesser, check).await?;
    // Every earlier cookie of a browser belonged to the old password.
    with_cookies(&app, None).await
}

/// Asks for the password and the code again.
pub(super) async fn recovery_key(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LoginRequest>,
) -> ApiResult<Json<RecoveryKey>> {
    let guesser = guesser(&app, &headers, client).await?;
    let password = Zeroizing::new(request.password);
    let check = app
        .admin
        .confirm_again(password, request.code.as_deref(), now_ms());
    guarded(&app, guesser, check).await?;
    Ok(Json(RecoveryKey {
        key: app.store.recovery_key().to_string(),
    }))
}

pub(super) async fn recovery_key_saved(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    app.admin.set_recovery_key_saved().await?;
    Ok(StatusCode::NO_CONTENT)
}
