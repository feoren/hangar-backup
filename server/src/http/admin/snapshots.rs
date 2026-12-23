//! Backups: browsing, searching, downloading, restoring, keeping and deleting them.

use std::sync::Arc;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::admin::{
    CommandStatus, ImageRestoreRequest, RestoreRequest, SnapshotEntry, SnapshotFolder,
    SnapshotSearch, DEFAULT_SEARCH_ENTRIES, MAX_SEARCH_CHARS, MAX_SEARCH_ENTRIES,
};
use hangar_backup_protocol::watch::{DeleteSnapshots, DeletedSnapshots, KeepRequest};
use serde::Deserialize;

use crate::app::App;
use crate::clock::now_ms;
use crate::http::error::{ApiError, ApiResult};
use crate::http::{download, Body};
use crate::store::Search;

pub(super) async fn remove_snapshot(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.store.delete_snapshot(path?.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_snapshots(
    State(app): State<Arc<App>>,
    Body(request): Body<DeleteSnapshots>,
) -> ApiResult<Json<DeletedSnapshots>> {
    Ok(Json(app.store.delete_snapshots(&request.ids).await?))
}

pub(super) async fn keep(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<KeepRequest>,
) -> ApiResult<StatusCode> {
    app.store.keep_snapshot(path?.0, &request.label).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn release(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.store.release_snapshot(path?.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Entries of a folder in one answer.
const FOLDER_ENTRIES: usize = 1000;

#[derive(Deserialize)]
pub(super) struct FolderQuery {
    path: Option<String>,
    after: Option<String>,
}

fn snapshot_entry(entry: hangar_backup_protocol::Entry) -> SnapshotEntry {
    SnapshotEntry {
        name: entry.path.rsplit('/').next().unwrap_or_default().to_owned(),
        kind: (&entry.kind).into(),
        modified_ns: entry.modified_ns,
        path: entry.path,
    }
}

pub(super) async fn folder(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FolderQuery>, QueryRejection>,
) -> ApiResult<Json<SnapshotFolder>> {
    let (snapshot, Query(query)) = (path?.0, query?);
    let (path, after) = (query.path.as_deref(), query.after.as_deref());
    let folder = app
        .store
        .folder(snapshot, path, after, FOLDER_ENTRIES)
        .await?;
    Ok(Json(SnapshotFolder {
        entries: folder.entries.into_iter().map(snapshot_entry).collect(),
        next: folder.next,
    }))
}

#[derive(Deserialize)]
pub(super) struct SearchQuery {
    q: String,
    path: Option<String>,
    after: Option<String>,
    limit: Option<usize>,
}

/// Looks through a whole snapshot for names that hold a text.
pub(super) async fn search(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<SearchQuery>, QueryRejection>,
) -> ApiResult<Json<SnapshotSearch>> {
    let (snapshot, Query(query)) = (path?.0, query?);
    let text = query.q.trim();
    if text.is_empty() || text.chars().count() > MAX_SEARCH_CHARS {
        let message = "the text to search for has 1 to 255 characters";
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "query",
            message,
        ));
    }
    let limit = query
        .limit
        .unwrap_or(DEFAULT_SEARCH_ENTRIES)
        .clamp(1, MAX_SEARCH_ENTRIES);
    let found = app
        .store
        .search(
            snapshot,
            Search {
                text,
                folder: query.path.as_deref(),
                after: query.after.as_deref(),
                limit,
            },
        )
        .await?;
    Ok(Json(SnapshotSearch {
        entries: found.entries.into_iter().map(snapshot_entry).collect(),
        next: found.next,
    }))
}

#[derive(Deserialize)]
pub(super) struct FileQuery {
    path: String,
}

pub(super) async fn file(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let entry = app.store.entry(path?.0, &query?.path).await?;
    Ok(download::answer(app, entry).await?)
}

pub(super) async fn restore(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<RestoreRequest>,
) -> ApiResult<Json<CommandStatus>> {
    let status = app
        .commands
        .order_restore(path?.0, request, now_ms())
        .await?;
    app.changes.send_replace(());
    Ok(Json(status))
}

pub(super) async fn restore_image(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<ImageRestoreRequest>,
) -> ApiResult<Json<CommandStatus>> {
    let status = app
        .commands
        .order_image_restore(path?.0, request, now_ms())
        .await?;
    app.changes.send_replace(());
    Ok(Json(status))
}
