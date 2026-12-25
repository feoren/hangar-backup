//! Backups: browsing, searching, downloading, restoring, keeping and deleting them.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, Request, State};
use axum::http::{Method, StatusCode, Version};
use axum::middleware::Next;
use axum::response::Response;
use axum::Json;
use hangar_backup_protocol::admin::{
    CommandStatus, ImageRestoreRequest, RestoreRequest, SnapshotEntry, SnapshotFolder,
    SnapshotSearch, DEFAULT_SEARCH_ENTRIES, MAX_SEARCH_CHARS, MAX_SEARCH_ENTRIES,
};
use hangar_backup_protocol::ease::{ChangesPage, DeviceSearch};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::{DeleteSnapshots, DeletedSnapshots, KeepRequest};
use hangar_backup_protocol::Entry;
use serde::Deserialize;

use crate::admin::{AdminSession, Session};
use crate::app::App;
use crate::archive::{Order, Told};
use crate::clock::now_ms;
use crate::http::error::{ApiError, ApiResult};
use crate::http::reading::Reading;
use crate::http::{download, preview as show, zip as archive, Body};
use crate::room::Place;
use crate::store::Search;

pub(super) async fn remove_snapshot(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    // A trial of one that stays goes on.
    let free = app.store.unlocked(&[id]).await?;
    app.commands.withdraw_trials(&free, now_ms()).await?;
    app.store.delete_snapshot(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn remove_snapshots(
    _: AdminSession,
    State(app): State<Arc<App>>,
    Body(request): Body<DeleteSnapshots>,
) -> ApiResult<Json<DeletedSnapshots>> {
    let free = app.store.unlocked(&request.ids).await?;
    app.commands.withdraw_trials(&free, now_ms()).await?;
    Ok(Json(app.store.delete_snapshots(&request.ids).await?))
}

pub(super) async fn keep(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<KeepRequest>,
) -> ApiResult<StatusCode> {
    app.store.keep_snapshot(path?.0, &request.label).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn release(
    _: AdminSession,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let snapshot = path?.0;
    let device = app.activity.kept_backup(snapshot).await?;
    app.store.release_snapshot(snapshot).await?;
    if let Some(device) = device {
        let deed = Deed::BackupReleased;
        app.activity.done(deed, Some(&device), now_ms()).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Entries of a folder in one answer.
const FOLDER_ENTRIES: usize = 1000;

/// So long a request waits until others are through with their file lists.
const LIST_PATIENCE: Duration = Duration::from_secs(20);

/// File lists take memory while they are read, however many ask for them.
async fn list_place(app: &App, session: Session) -> ApiResult<Place> {
    let place = app.lists.take(session.person(), 1, LIST_PATIENCE).await;
    place.ok_or_else(|| ApiError::busy(1))
}

/// For the routes that read file lists: one place among them until the answer is made.
pub(super) async fn in_turn(
    session: Session,
    State(app): State<Arc<App>>,
    request: Request,
    next: Next,
) -> ApiResult<Response> {
    let _place = list_place(&app, session).await?;
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
pub(super) struct FolderQuery {
    path: Option<String>,
    after: Option<String>,
}

fn snapshot_entry(entry: Entry) -> SnapshotEntry {
    SnapshotEntry {
        name: entry.path.rsplit('/').next().unwrap_or_default().to_owned(),
        kind: (&entry.kind).into(),
        modified_ns: entry.modified_ns,
        path: entry.path,
    }
}

pub(super) async fn folder(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FolderQuery>, QueryRejection>,
) -> ApiResult<Json<SnapshotFolder>> {
    let (snapshot, Query(query)) = (path?.0, query?);
    let (path, after) = (query.path.as_deref(), query.after.as_deref());
    let folder = app
        .store
        .folder(session.person(), snapshot, path, after, FOLDER_ENTRIES)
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

fn searched_for(text: &str) -> ApiResult<&str> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_SEARCH_CHARS {
        let message = "the text to search for has 1 to 255 characters";
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "query",
            message,
        ));
    }
    Ok(text)
}

#[derive(Deserialize)]
pub(super) struct DeviceSearchQuery {
    q: String,
    cursor: Option<String>,
}

/// Looks through all backups of a device, a piece with each request.
pub(super) async fn device_search(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<DeviceSearchQuery>, QueryRejection>,
) -> ApiResult<Json<DeviceSearch>> {
    let (device, Query(query)) = (path?.0, query?);
    let text = searched_for(&query.q)?;
    let found = app
        .store
        .search_device(session.person(), device, text, query.cursor.as_deref());
    Ok(Json(found.await?))
}

#[derive(Deserialize)]
pub(super) struct ChangesQuery {
    since: i64,
    cursor: Option<String>,
}

pub(super) async fn changes(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<ChangesQuery>, QueryRejection>,
) -> ApiResult<Json<ChangesPage>> {
    let (snapshot, Query(query)) = (path?.0, query?);
    let changes = app.store.changes(
        session.person(),
        query.since,
        snapshot,
        query.cursor.as_deref(),
    );
    Ok(Json(changes.await?))
}

/// Looks through a whole snapshot for names that hold a text.
pub(super) async fn search(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<SearchQuery>, QueryRejection>,
) -> ApiResult<Json<SnapshotSearch>> {
    let (snapshot, Query(query)) = (path?.0, query?);
    let text = searched_for(&query.q)?;
    let limit = query
        .limit
        .unwrap_or(DEFAULT_SEARCH_ENTRIES)
        .clamp(1, MAX_SEARCH_ENTRIES);
    let found = app
        .store
        .search(
            session.person(),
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

/// With the place among the file lists, which stays taken until there is room for the download or
/// none: else any number of requests waited for it with their lists in memory.
async fn read_entry(
    app: &App,
    session: Session,
    snapshot: i64,
    path: &str,
) -> ApiResult<(Reading, Entry, Place)> {
    let place = list_place(app, session).await?;
    let entry = app.store.entry(session.person(), snapshot, path).await?;
    Ok((Reading { session, snapshot }, entry, place))
}

pub(super) async fn note_download(app: &App, reading: Reading) {
    let who = reading.session.person();
    app.activity
        .downloaded(who, reading.snapshot, now_ms())
        .await;
}

/// HEAD tells what GET would, without a place, the content or a line in the activity.
pub(super) async fn file(
    session: Session,
    method: Method,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let (reading, entry, listed) = read_entry(&app, session, path?.0, &query?.path).await?;
    if method == Method::HEAD {
        return download::head(&app, reading, &entry).await;
    }
    let response = download::answer(app.clone(), reading, entry, listed).await?;
    note_download(&app, reading).await;
    Ok(response)
}

pub(super) async fn preview(
    session: Session,
    method: Method,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let (reading, entry, listed) = read_entry(&app, session, path?.0, &query?.path).await?;
    let is_head = method == Method::HEAD;
    let response = show::answer(app.clone(), reading, entry, method, listed).await?;
    if !is_head {
        note_download(&app, reading).await;
    }
    Ok(response)
}

#[derive(Deserialize)]
pub(super) struct ZipQuery {
    path: Option<String>,
    #[serde(default)]
    offset_minutes: i32,
}

/// HEAD as for a file.
pub(super) async fn zip(
    session: Session,
    method: Method,
    version: Version,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<ZipQuery>, QueryRejection>,
) -> ApiResult<Response> {
    archive::needs_chunks(version)?;
    let (snapshot, Query(query)) = (path?.0, query?);
    let reading = Reading { session, snapshot };
    // Said here: further on a backup that is not theirs would be one that is no longer theirs.
    app.store.visible(session.person(), snapshot).await?;
    let order = Order {
        snapshot,
        folder: query.path,
        offset_minutes: query.offset_minutes,
        told: Told::Whole,
    };
    if method == Method::HEAD {
        return archive::head(&app, reading, &order).await;
    }
    let response = archive::answer(app.clone(), reading, order).await?;
    note_download(&app, reading).await;
    Ok(response)
}

pub(super) async fn restore(
    session: Session,
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<RestoreRequest>,
) -> ApiResult<Json<CommandStatus>> {
    let status = app
        .commands
        .order_restore_as(session.person(), path?.0, request, now_ms())
        .await?;
    app.changes.send_replace(());
    Ok(Json(status))
}

pub(super) async fn restore_image(
    _: AdminSession,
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
