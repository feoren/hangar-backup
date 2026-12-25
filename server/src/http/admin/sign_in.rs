//! Setting up, signing in and out, the password, the second factor and the recovery key.

use std::future::Future;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hangar_backup_protocol::admin::{
    PasswordChange, PasswordRequest, RecoveryKey, SessionInfo, SessionState, SetupRequest, Ticket,
    TicketRequest,
};
use hangar_backup_protocol::people::SignInRequest;
use hangar_backup_protocol::watch::{
    LoginRequest, RecoveryCodes, SecondFactor, SecondFactorCode, SecondFactorSecret,
};
use zeroize::Zeroizing;

use super::confirming::Shown;
use super::cookies::{
    browser_cookie, cookie, cookie_values, current_session, page_secret, session_tokens, signed_in,
    still_signed_in,
};
use crate::admin::{AdminError, AdminSession, Claim, Session};
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::confirmed::Confirmed;
use crate::http::error::{ApiError, ApiResult};
use crate::http::{Body, Client};
use crate::person::Person;
use crate::second_factor::FactorError;
use crate::{browsers, VERSION};

/// Who an attempt counts for: a browser this very person signed in with before, or else the address.
pub(super) fn guesser(
    app: &App,
    claim: &mut Claim,
    headers: &HeaderMap,
    client: Client,
) -> Guesser {
    // A cookie set with a longer path comes first, whoever set it: every one is looked at.
    let mut values: Vec<&str> = cookie_values(headers, browser_cookie(app)).collect();
    // Before the first sign-in after the update the browser has only the one without the prefix.
    // Its signature counts, not where it came from, so an attack during the update keeps no admin
    // out.
    if app.is_https() {
        values.extend(cookie_values(headers, browsers::COOKIE));
    }
    let known = app.admin.known_browser(claim, &values);
    match (claim.who(), known) {
        (Some(who), Some(browser)) => Guesser::Browser(who, browser),
        _ => Guesser::Address(client.0),
    }
}

pub(super) async fn session(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> ApiResult<Json<SessionInfo>> {
    let session = match current_session(&app, &headers).await {
        Ok(session) => Some(session),
        Err(AdminError::SignedOut) => None,
        Err(error) => return Err(error.into()),
    };
    let who = session.map(Session::person);
    let state = match who {
        Some(_) => SessionState::SignedIn,
        None if app.admin.is_set_up().await? => SessionState::SignedOut,
        None => SessionState::Setup,
    };
    Ok(Json(SessionInfo {
        state,
        server_version: who.map(|_| VERSION.to_owned()),
        // The recovery key is the admin's affair.
        recovery_key_saved: who == Some(Person::Admin) && app.admin.recovery_key_saved().await?,
        role: who.map(Person::role),
        name: match who {
            Some(Person::Member(id)) => app.members.name(id).await?,
            Some(Person::Admin) | None => None,
        },
        has_members: app.members.any().await?,
    }))
}

/// Runs a check of a password or code under the limit for guessing. A check of the password alone
/// must not succeed while the second factor is on: success clears the count.
///
/// `whose` says who has shown a password. The count of an address belongs to everybody behind it,
/// so only the admin clears it: a member could otherwise guess at the admin's password for ever,
/// with a sign-in of their own after every few. The count of a browser is its person's alone.
pub(super) async fn guarded<T>(
    app: &App,
    guesser: Guesser,
    check: impl Future<Output = Result<T, AdminError>>,
    whose: impl FnOnce(&T) -> Person,
) -> ApiResult<T> {
    app.attempts
        .begin(guesser, now_ms())
        .map_err(ApiError::too_many_attempts)?;
    let result = check.await;
    match &result {
        Ok(done) => match (guesser, whose(done)) {
            (Guesser::Browser(..), _) | (_, Person::Admin) => app.attempts.succeeded(guesser),
            (Guesser::Address(_), Person::Member(_)) => app.attempts.undo(guesser),
        },
        // A right password without its code does not take back what was counted: whoever knows it
        // would otherwise have endless guesses at the code.
        Err(
            AdminError::WrongPassword
            | AdminError::WrongCode
            | AdminError::Invite
            | AdminError::Passkey
            | AdminError::Factor(
                FactorError::CodeNeeded | FactorError::Code | FactorError::Paused(_),
            ),
        ) => {}
        Err(_) => app.attempts.undo(guesser),
    }
    Ok(result?)
}

/// [`guarded`] for a password of somebody known before.
async fn guarded_for<T>(
    app: &App,
    guesser: Guesser,
    who: Person,
    check: impl Future<Output = Result<T, AdminError>>,
) -> ApiResult<T> {
    guarded(app, guesser, check, |_| who).await
}

pub(super) async fn set_up(
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<SetupRequest>,
) -> ApiResult<Response> {
    let password = Zeroizing::new(request.password);
    let check = app.admin.set_up(&request.setup_code, password, now_ms());
    let session = guarded_for(&app, Guesser::Address(client.0), Person::Admin, check).await?;
    signed_in(&app, &session, Person::Admin).await
}

pub(super) async fn log_in(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<SignInRequest>,
) -> ApiResult<Response> {
    let mut claim = app.admin.claim(request.name.as_deref()).await?;
    let who = claim.who();
    let guesser = guesser(&app, &mut claim, &headers, client);
    claim.beside(&session_tokens(&app, &headers));
    let password = Zeroizing::new(request.password);
    let check = async {
        let code = request.code.as_deref();
        let session = app.admin.log_in(claim, password, code, now_ms()).await;
        if let Err(AdminError::WrongPassword | AdminError::Factor(FactorError::Code)) = session {
            note_failure(&app, who);
        }
        // Whoever has a session is somebody.
        Ok((session?, who.ok_or(AdminError::WrongPassword)?))
    };
    let (session, who) = guarded(&app, guesser, check, |(_, who)| *who).await?;
    signed_in(&app, &session, who).await
}

/// The list of what happened hears of a failure after the answer has gone: how long that takes
/// depends on whether somebody has the name.
pub(super) fn note_failure(app: &Arc<App>, who: Option<Person>) {
    let app = app.clone();
    tokio::spawn(async move { app.activity.sign_in_failed(who, now_ms()).await });
}

pub(super) async fn second_factor(
    session: Session,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<SecondFactor>> {
    Ok(Json(app.admin.second_factor(session.person()).await?))
}

pub(super) async fn begin_second_factor(
    session: Session,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordRequest>,
) -> ApiResult<Json<SecondFactorSecret>> {
    let who = session.person();
    let mut claim = app.admin.claim_of(who).await?;
    let guesser = guesser(&app, &mut claim, &headers, client);
    let password = Zeroizing::new(request.password);
    let check = app.admin.begin_second_factor(claim, password, now_ms());
    Ok(Json(guarded_for(&app, guesser, who, check).await?))
}

pub(super) async fn confirm_second_factor(
    session: Session,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<SecondFactorCode>,
) -> ApiResult<Json<RecoveryCodes>> {
    let who = session.person();
    let mut claim = app.admin.claim_of(who).await?;
    let guesser = guesser(&app, &mut claim, &headers, client);
    let check = app
        .admin
        .confirm_second_factor(session, &request.code, now_ms());
    let codes = guarded_for(&app, guesser, who, check).await?;
    cut_off_sticks(&app, who);
    Ok(Json(codes))
}

/// After the password or the second factor changed, which ended their access.
fn cut_off_sticks(app: &App, who: Person) {
    if who == Person::Admin {
        app.rescue.forget_all();
    }
}

pub(super) async fn disable_second_factor(
    session: Session,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LoginRequest>,
) -> ApiResult<StatusCode> {
    let who = session.person();
    let mut claim = app.admin.claim_of(who).await?;
    let guesser = guesser(&app, &mut claim, &headers, client);
    let password = Zeroizing::new(request.password);
    let code = request.code.as_deref();
    let check = app
        .admin
        .disable_second_factor(session, claim, password, code, now_ms());
    guarded_for(&app, guesser, who, check).await?;
    cut_off_sticks(&app, who);
    Ok(StatusCode::NO_CONTENT)
}

/// By the secret alone, see [`crate::admin::Admin::log_out`].
pub(super) async fn log_out(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let tokens = session_tokens(&app, &headers);
    let is_its_cookie = app.admin.log_out(&tokens, page_secret(&headers)?).await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if is_its_cookie {
        let cookie = cookie(&app, "", 0)?;
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// For what the browser loads by itself, without the secret of the page.
pub(super) async fn ticket(
    session: Session,
    State(app): State<Arc<App>>,
    Body(request): Body<TicketRequest>,
) -> ApiResult<Json<Ticket>> {
    let ticket = app.tickets.issue(session, &request.address, now_ms())?;
    Ok(Json(Ticket {
        ticket: ticket.to_string(),
    }))
}

pub(super) async fn change_password(
    session: Session,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordChange>,
) -> ApiResult<Response> {
    let who = session.person();
    let mut claim = app.admin.claim_of(who).await?;
    let guesser = guesser(&app, &mut claim, &headers, client);
    let (old, new) = (Zeroizing::new(request.old), Zeroizing::new(request.new));
    let code = request.code.as_deref();
    let check = app
        .admin
        .change_password(session, claim, old, new, code, now_ms());
    guarded_for(&app, guesser, who, check).await?;
    cut_off_sticks(&app, who);
    // Every earlier cookie of a browser belonged to the old password.
    still_signed_in(&app, who).await
}

/// Before the admin does what a session alone is not enough for. The answer is asked again where it is
/// done: [`Confirmed::holds`].
pub(super) async fn confirm_again(
    app: &App,
    session: AdminSession,
    client: Client,
    headers: &HeaderMap,
    password: Zeroizing<String>,
    code: Option<&str>,
) -> ApiResult<Confirmed> {
    confirm_person(app, session.session(), client, headers, password, code).await
}

/// [`confirm_again`] for whoever is signed in.
pub(super) async fn confirm_person(
    app: &App,
    session: Session,
    client: Client,
    headers: &HeaderMap,
    password: Zeroizing<String>,
    code: Option<&str>,
) -> ApiResult<Confirmed> {
    let who = session.person();
    let mut claim = app.admin.claim_of(who).await?;
    let guesser = guesser(app, &mut claim, headers, client);
    let check = app
        .admin
        .confirm_again(session, claim, password, code, now_ms());
    guarded_for(app, guesser, who, check).await
}

/// [`confirm_again`] with what came beside the settings. Without a password nobody guessed anything,
/// so that is not counted.
pub(super) async fn confirm_with(
    app: &App,
    session: AdminSession,
    client: Client,
    headers: &HeaderMap,
    shown: Shown,
) -> ApiResult<Confirmed> {
    let password = shown.password.ok_or(AdminError::WrongPassword)?;
    let code = shown.code.as_deref();
    confirm_again(app, session, client, headers, password, code).await
}

/// Asks for the password and the code again.
pub(super) async fn recovery_key(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<LoginRequest>,
) -> ApiResult<Json<RecoveryKey>> {
    let password = Zeroizing::new(request.password);
    let code = request.code.as_deref();
    let confirmed = confirm_again(&app, session, client, &headers, password, code).await?;
    app.admin.require(&confirmed).await?;
    Ok(Json(RecoveryKey {
        key: app.store.recovery_key().to_string(),
    }))
}

pub(super) async fn recovery_key_saved(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<StatusCode> {
    app.admin.set_recovery_key_saved().await?;
    Ok(StatusCode::NO_CONTENT)
}
