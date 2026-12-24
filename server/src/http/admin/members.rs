//! The members, the way in for them, and what everybody did.

use std::sync::Arc;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::people::{
    Activity, JoinRequest, Member, MemberInvite, MemberLock, MemberSettings,
};
use hangar_backup_protocol::watch::LoginRequest;
use serde::Deserialize;
use zeroize::Zeroizing;

use super::confirming::Confirming;
use super::cookies::with_cookies;
use super::sign_in::{confirm_again, confirm_with, guarded};
use crate::admin::AdminSession;
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::confirmed::{Asked, Confirmed};
use crate::http::error::ApiResult;
use crate::http::{Body, Client};
use crate::members::MemberError;

pub(super) async fn members(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Vec<Member>>> {
    Ok(Json(app.members.list(now_ms()).await?))
}

pub(super) async fn add_member(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(Confirming { settings, shown }): Body<Confirming<MemberSettings>>,
) -> ApiResult<Json<MemberInvite>> {
    let add = async |asked: Asked<'_>| app.members.add(&settings, asked, now_ms()).await;
    let answer = match add(Asked::Session).await {
        Err(MemberError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            add(Asked::Confirmed(&confirmed)).await?
        }
        answer => answer?,
    };
    Ok(Json(answer))
}

pub(super) async fn change_member(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
    Body(Confirming { settings, shown }): Body<Confirming<MemberSettings>>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    let change = async |asked: Asked<'_>| app.members.change(id, &settings, asked, now_ms()).await;
    match change(Asked::Session).await {
        Err(MemberError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            change(Asked::Confirmed(&confirmed)).await?;
        }
        answer => answer?,
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_member(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    app.members.remove(id, now_ms()).await?;
    // If this does not happen, the orders end when their devices ask for them.
    app.commands.withdraw_of(id, now_ms()).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn invite_member(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<LoginRequest>,
) -> ApiResult<Json<MemberInvite>> {
    let id = path?.0;
    let confirmed = confirm_about(&app, id, session, client, &headers, request).await?;
    let asked = Asked::Confirmed(&confirmed);
    Ok(Json(app.members.invite(id, asked, now_ms()).await?))
}

/// The password of the admin for something about a member.
async fn confirm_about(
    app: &App,
    id: i64,
    session: AdminSession,
    client: Client,
    headers: &HeaderMap,
    request: LoginRequest,
) -> ApiResult<Confirmed> {
    // Else a code is used up for a member who is gone.
    if app.members.name(id).await?.is_none() {
        return Err(MemberError::Unknown.into());
    }
    let password = Zeroizing::new(request.password);
    let code = request.code.as_deref();
    confirm_again(app, session, client, headers, password, code).await
}

pub(super) async fn lock_member(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
    Body(Confirming { settings, shown }): Body<Confirming<MemberLock>>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    let locked = settings.locked;
    let set = async |asked: Asked<'_>| app.members.set_locked(id, locked, asked, now_ms()).await;
    match set(Asked::Session).await {
        Err(MemberError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            set(Asked::Confirmed(&confirmed)).await?;
        }
        answer => answer?,
    }
    if locked {
        // Else they would go on once the member is let in again.
        app.commands.withdraw_of(id, now_ms()).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn disable_member_factor(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<LoginRequest>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    let confirmed = confirm_about(&app, id, session, client, &headers, request).await?;
    let asked = Asked::Confirmed(&confirmed);
    app.members
        .remove_second_factor(id, asked, now_ms())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Without a session: the code is what lets somebody in.
pub(super) async fn join(
    State(app): State<Arc<App>>,
    client: Client,
    Body(request): Body<JoinRequest>,
) -> ApiResult<Response> {
    let password = Zeroizing::new(request.password);
    let code = Zeroizing::new(request.code);
    let check = app.admin.join(&code, password, now_ms());
    let whose = |(_, who): &(_, _)| *who;
    let (token, who) = guarded(&app, Guesser::Address(client.0), check, whose).await?;
    with_cookies(&app, Some(&token), who).await
}

#[derive(Deserialize)]
pub(super) struct ActivityQuery {
    before: Option<i64>,
    limit: Option<u32>,
}

pub(super) async fn activity(
    _: AdminSession,
    State(app): State<Arc<App>>,
    query: Result<Query<ActivityQuery>, QueryRejection>,
) -> ApiResult<Json<Vec<Activity>>> {
    let Query(query) = query?;
    Ok(Json(app.activity.list(query.before, query.limit).await?))
}
