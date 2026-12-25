//! Making passkeys, and signing in with one.

use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::passkey::{
    NewPasskey, Passkey, PasskeyChallenge, PasskeyCreation, PasskeyLogin, Passkeys,
};
use hangar_backup_protocol::watch::LoginRequest;
use zeroize::Zeroizing;

use super::cookies::{session_tokens, signed_in};
use super::sign_in::{confirm_person, guarded, guesser, note_failure};
use crate::admin::{AdminError, Session};
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::http::error::ApiResult;
use crate::http::{Body, Client};
use crate::passkeys::Known;

pub(super) async fn list(
    session: Session,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Passkeys>> {
    Ok(Json(app.passkeys.list(session.person()).await?))
}

pub(super) async fn begin(
    session: Session,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LoginRequest>,
) -> ApiResult<Json<PasskeyCreation>> {
    app.passkeys.is_possible()?;
    let password = Zeroizing::new(request.password);
    let code = request.code.as_deref();
    let confirmed = confirm_person(&app, session, client, &headers, password, code).await?;
    Ok(Json(app.passkeys.begin(confirmed, now_ms()).await?))
}

pub(super) async fn save(
    session: Session,
    State(app): State<Arc<App>>,
    Body(request): Body<NewPasskey>,
) -> ApiResult<Json<Passkey>> {
    Ok(Json(app.passkeys.save(session, &request, now_ms()).await?))
}

/// The session is enough: it takes a way in away and adds none.
pub(super) async fn remove(
    session: Session,
    State(app): State<Arc<App>>,
    id: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let Path(id) = id?;
    app.passkeys.remove(session.person(), id, now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn challenge(State(app): State<Arc<App>>) -> ApiResult<Json<PasskeyChallenge>> {
    Ok(Json(app.passkeys.challenge(now_ms())?))
}

/// Under the same limit as a password.
pub(super) async fn log_in(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasskeyLogin>,
) -> ApiResult<Response> {
    let known = app.passkeys.known(&request).await?;
    let who = known.as_ref().map(Known::who);
    let guesser = match who {
        Some(who) => {
            let mut claim = app.admin.claim_of(who).await?;
            guesser(&app, &mut claim, &headers, client)
        }
        None => Guesser::Address(client.0),
    };
    let tokens: Vec<_> = session_tokens(&app, &headers)
        .into_iter()
        .map(|token| Zeroizing::new(token.to_owned()))
        .collect();
    let check = async {
        let done = app
            .passkeys
            .log_in(&request, known, &tokens, now_ms())
            .await;
        if let Err(AdminError::Passkey) = done {
            note_failure(&app, who);
        }
        done
    };
    let (session, who) = guarded(&app, guesser, check, |(_, who)| *who).await?;
    signed_in(&app, &session, who).await
}
