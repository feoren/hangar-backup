//! Jobs, their runs, restores and what is asked of a device.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use hangar_backup_protocol::admin::{CommandStatus, Restore, Run, RunDetails, RunJobRequest};
use hangar_backup_protocol::ease::{
    LargeFolders, ListedJob, MoveAnswer, MoveRequest, TrialSettings, TrialStatus,
};
use hangar_backup_protocol::{Job, JobSettings, RunState};
use serde::Deserialize;

use super::confirming::Confirming;
use super::sign_in::confirm_with;
use crate::admin::{AdminSession, Session};
use crate::app::App;
use crate::clock::now_ms;
use crate::confirmed::Asked;
use crate::http::error::{ApiError, ApiResult};
use crate::http::{Body, Client};
use crate::jobs::{JobsError, RunFilter, RunResult};

pub(super) async fn jobs(
    session: Session,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Vec<ListedJob>>> {
    let who = session.person();
    // First, so that a job that is turned on in between is not shown as off for no reason.
    let held = app.jobs.held(who).await?;
    let jobs = app.jobs.list_of(who).await?.into_iter();
    let jobs = jobs.map(|job| ListedJob {
        held: held.get(&job.id).copied().filter(|_| !job.settings.enabled),
        job,
    });
    Ok(Json(jobs.collect()))
}

/// Takes over jobs on another device.
pub(super) async fn move_jobs(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<MoveRequest>,
) -> ApiResult<Json<MoveAnswer>> {
    let moved = app
        .commands
        .move_jobs(&app.store, path?.0, request, now_ms());
    let answer = moved.await?;
    app.changes.send_replace(());
    Ok(Json(answer))
}

pub(super) async fn trials(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<TrialStatus>> {
    Ok(Json(app.commands.trials().await?))
}

pub(super) async fn save_trials(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(settings): Body<TrialSettings>,
) -> ApiResult<StatusCode> {
    app.commands.save_trials(settings).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn try_job(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<CommandStatus>> {
    let status = app
        .commands
        .order_trial(&app.store, path?.0, now_ms())
        .await?;
    app.changes.send_replace(());
    Ok(Json(status))
}

#[derive(Deserialize)]
pub(super) struct LargeQuery {
    path: Option<String>,
}

/// How long an answer is worked on before the browser has to ask again.
const LARGE_LIMIT: Duration = Duration::from_secs(20);

/// What takes most room in the newest backup.
pub(super) async fn large(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<LargeQuery>, QueryRejection>,
) -> ApiResult<Json<LargeFolders>> {
    let folder = query?.0.path;
    let snapshot = app.jobs.newest_files(path?.0).await?;
    let large = app.store.large(snapshot, folder.as_deref(), LARGE_LIMIT);
    large.await?.map(Json).ok_or_else(ApiError::unfinished)
}

pub(super) async fn create_job(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(settings): Body<JobSettings>,
) -> ApiResult<Json<Job>> {
    let job = app.jobs.create(path?.0, settings).await?;
    app.changes.send_replace(());
    Ok(Json(job))
}

pub(super) async fn change_job(
    session: AdminSession,
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    path: Result<Path<i64>, PathRejection>,
    Body(Confirming { settings, shown }): Body<Confirming<JobSettings>>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    let change = async |asked: Asked<'_>| app.jobs.change_asked(id, &settings, asked).await;
    match change(Asked::Session).await {
        Err(JobsError::Unconfirmed) => {
            let confirmed = confirm_with(&app, session, client, &headers, shown).await?;
            change(Asked::Confirmed(&confirmed)).await?;
        }
        answer => answer?,
    }
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_job(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    app.jobs.check_unlocked(id).await?;
    app.commands.withdraw_trials_of(id, now_ms()).await?;
    app.jobs.remove(id).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn run_job(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<RunJobRequest>,
) -> ApiResult<Json<CommandStatus>> {
    let status = app
        .commands
        .order_run(path?.0, request.kind, now_ms())
        .await?;
    app.changes.send_replace(());
    Ok(Json(status))
}

/// How far a restore that runs has come, from what its agent told.
fn with_progress(app: &App, mut restore: Restore) -> Restore {
    if restore.state == RunState::Running {
        restore.progress = app.restores.progress(restore.id);
    }
    restore
}

pub(super) async fn restores(
    session: Session,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Vec<Restore>>> {
    let restores = app.commands.restores(session.person()).await?;
    let restores = restores
        .into_iter()
        .map(|restore| with_progress(&app, restore));
    Ok(Json(restores.collect()))
}

pub(super) async fn restore_status(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Restore>> {
    let restore = app.commands.restore_of(session.person(), path?.0).await?;
    Ok(Json(with_progress(&app, restore)))
}

pub(super) async fn command(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<CommandStatus>> {
    Ok(Json(
        app.commands.status_of(session.person(), path?.0).await?,
    ))
}

pub(super) async fn cancel_command(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    let cancelled = app.commands.cancel_of(session.person(), id, now_ms());
    cancelled.await?;
    app.restores.forget_command(id);
    // A stick would go on with its next request.
    if let Some(device) = app.commands.device_of_stick(id).await? {
        app.rescue.end(&app.commands, device, now_ms()).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct RunsQuery {
    device_id: Option<i64>,
    job_id: Option<i64>,
    result: Option<RunResult>,
    before: Option<i64>,
    limit: Option<u32>,
}

pub(super) async fn runs(
    session: Session,
    State(app): State<Arc<App>>,
    query: Result<Query<RunsQuery>, QueryRejection>,
) -> ApiResult<Json<Vec<Run>>> {
    let Query(query) = query?;
    let filter = RunFilter {
        device: query.device_id,
        job: query.job_id,
        result: query.result,
        before: query.before,
        limit: query.limit,
    };
    let mut runs = app.jobs.runs_of(session.person(), filter).await?;
    for run in &mut runs {
        run.current_path = app.path(run);
    }
    Ok(Json(runs))
}

pub(super) async fn run(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<RunDetails>> {
    let who = session.person();
    let mut run = app.jobs.run_of(who, path?.0).await?;
    let report = app.store.report(run.id).await?;
    let report = app.jobs.told(who, run.job_id, report).await?;
    run.current_path = app.path(&run);
    run.message = report.message;
    Ok(Json(RunDetails {
        run,
        reason: report.reason,
        warnings: report.warnings,
    }))
}

/// The device learns it with its next sign of life.
pub(super) async fn cancel_run(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.store.cancel_run(path?.0).await?;
    Ok(StatusCode::NO_CONTENT)
}
