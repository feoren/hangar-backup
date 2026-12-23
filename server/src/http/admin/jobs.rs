//! Jobs, their runs, restores and what is asked of a device.

use std::sync::Arc;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use hangar_backup_protocol::admin::{CommandStatus, Restore, Run, RunDetails, RunJobRequest};
use hangar_backup_protocol::{Job, JobSettings, RunState};
use serde::Deserialize;

use crate::app::App;
use crate::clock::now_ms;
use crate::http::error::ApiResult;
use crate::http::Body;
use crate::jobs::RunFilter;

pub(super) async fn jobs(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<Job>>> {
    Ok(Json(app.jobs.list().await?))
}

pub(super) async fn create_job(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(settings): Body<JobSettings>,
) -> ApiResult<Json<Job>> {
    let job = app.jobs.create(path?.0, settings).await?;
    app.changes.send_replace(());
    Ok(Json(job))
}

pub(super) async fn change_job(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(settings): Body<JobSettings>,
) -> ApiResult<StatusCode> {
    app.jobs.change(path?.0, &settings).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_job(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.jobs.remove(path?.0).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn run_job(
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

pub(super) async fn restores(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<Restore>>> {
    let restores = app.commands.restores().await?;
    let restores = restores
        .into_iter()
        .map(|restore| with_progress(&app, restore));
    Ok(Json(restores.collect()))
}

pub(super) async fn restore_status(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Restore>> {
    let restore = app.commands.restore_of(path?.0).await?;
    Ok(Json(with_progress(&app, restore)))
}

pub(super) async fn command(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<CommandStatus>> {
    Ok(Json(app.commands.status(path?.0).await?))
}

pub(super) async fn cancel_command(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    app.commands.cancel(id, now_ms()).await?;
    app.restores.forget_command(id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct RunsQuery {
    device_id: Option<i64>,
    job_id: Option<i64>,
    before: Option<i64>,
    limit: Option<u32>,
}

pub(super) async fn runs(
    State(app): State<Arc<App>>,
    query: Result<Query<RunsQuery>, QueryRejection>,
) -> ApiResult<Json<Vec<Run>>> {
    let Query(query) = query?;
    let mut runs = app
        .jobs
        .runs(RunFilter {
            device: query.device_id,
            job: query.job_id,
            before: query.before,
            limit: query.limit,
        })
        .await?;
    for run in &mut runs {
        run.current_path = app.path(run);
    }
    Ok(Json(runs))
}

pub(super) async fn run(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<RunDetails>> {
    let mut run = app.jobs.run(path?.0).await?;
    let report = app.store.report(run.id).await?;
    run.current_path = app.path(&run);
    run.message = report.message;
    Ok(Json(RunDetails {
        run,
        warnings: report.warnings,
    }))
}

/// The device learns it with its next sign of life.
pub(super) async fn cancel_run(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.store.cancel_run(path?.0).await?;
    Ok(StatusCode::NO_CONTENT)
}
