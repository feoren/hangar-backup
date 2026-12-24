//! The members, the way in for them, and what everybody did.

use std::sync::Arc;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::people::{
    Activity, JoinRequest, Member, MemberInvite, MemberLock, MemberSettings,
};
use serde::Deserialize;
use zeroize::Zeroizing;

use super::cookies::with_cookies;
use super::sign_in::guarded;
use crate::admin::AdminSession;
use crate::app::App;
use crate::attempts::Guesser;
use crate::clock::now_ms;
use crate::http::error::ApiResult;
use crate::http::{Body, Client};

pub(super) async fn members(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Vec<Member>>> {
    Ok(Json(app.members.list(now_ms()).await?))
}

pub(super) async fn add_member(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(settings): Body<MemberSettings>,
) -> ApiResult<Json<MemberInvite>> {
    Ok(Json(app.members.add(&settings, now_ms()).await?))
}

pub(super) async fn change_member(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(settings): Body<MemberSettings>,
) -> ApiResult<StatusCode> {
    app.members.change(path?.0, &settings, now_ms()).await?;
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
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<MemberInvite>> {
    Ok(Json(app.members.invite(path?.0, now_ms()).await?))
}

pub(super) async fn lock_member(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<MemberLock>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    let locked = app.members.set_locked(id, request.locked, now_ms());
    locked.await?;
    if request.locked {
        // Else they would go on once the member is let in again.
        app.commands.withdraw_of(id, now_ms()).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_member_factor(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let removed = app.members.remove_second_factor(path?.0, now_ms());
    removed.await?;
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
