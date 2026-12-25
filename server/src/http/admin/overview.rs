//! The overview and the statistics.

use std::sync::Arc;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::Json;
use hangar_backup_protocol::admin::{DayFigures, Overview};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::StorageFigures;
use serde::Deserialize;

use crate::admin::{AdminSession, Session};
use crate::app::App;
use crate::clock::now_ms;
use crate::http::error::ApiResult;
use crate::person::Person;

pub(super) async fn overview(
    session: Session,
    State(app): State<Arc<App>>,
) -> ApiResult<Json<Overview>> {
    let who = session.person();
    let mut overview = app.jobs.overview(who, now_ms()).await?;
    overview.waiting = app.commands.waiting(who).await?;
    for run in &mut overview.running {
        run.current_path = app.path(run);
    }
    // The rest is about the whole server.
    if who != Person::Admin {
        return Ok(Json(overview));
    }
    overview.stored_bytes = app.stored_bytes(overview.latest.iter().map(|run| run.id).max());
    overview.sweep_blocked = app.sweep_blocked();
    overview.alarms = app.store.alarms().await?;
    overview.concerns = app.store.concerns().await?;
    overview.retention_held = app.store.retention_held().await?;
    overview.free_bytes = match app.store.free_bytes().await {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            eprintln!("error: asking for the free space: {error}");
            None
        }
    };
    Ok(Json(overview))
}

pub(super) async fn resume_retention(
    _: AdminSession,
    State(app): State<Arc<App>>,
) -> ApiResult<StatusCode> {
    let was_held = app.store.retention_held().await?;
    app.store.resume_retention().await?;
    if was_held {
        let deed = Deed::RetentionResumed;
        app.activity.done(deed, None, now_ms()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(super) struct StatisticsQuery {
    days: u32,
    /// How far the clock of the browser is ahead of UTC.
    offset_minutes: i32,
}

pub(super) async fn statistics(
    _: AdminSession,
    State(app): State<Arc<App>>,
    query: Result<Query<StatisticsQuery>, QueryRejection>,
) -> ApiResult<Json<Vec<DayFigures>>> {
    let Query(query) = query?;
    let figures = app
        .jobs
        .statistics(now_ms(), query.days, query.offset_minutes);
    Ok(Json(figures.await?))
}

pub(super) async fn storage(
    _: AdminSession,
    State(app): State<Arc<App>>,
    query: Result<Query<StatisticsQuery>, QueryRejection>,
) -> ApiResult<Json<StorageFigures>> {
    let Query(query) = query?;
    let figures = app.jobs.storage(now_ms(), query.days, query.offset_minutes);
    Ok(Json(figures.await?))
}
