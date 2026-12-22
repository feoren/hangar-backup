//! `/api/v1`: the web interface.

use std::future::Future;
use std::sync::Arc;

use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use hangar_backup_protocol::admin::{
    BrowseRequest, BrowseResponse, CommandStatus, DayFigures, Device, DeviceName, Enrollment,
    ImageRestoreRequest, Overview, PasswordChange, PasswordRequest, RecoveryKey, Restore,
    RestoreRequest, Run, RunDetails, RunJobRequest, SessionInfo, SessionState, SetupRequest,
    SnapshotEntry, SnapshotFolder, SnapshotSearch, DEFAULT_SEARCH_ENTRIES, MAX_SEARCH_CHARS,
    MAX_SEARCH_ENTRIES,
};
use hangar_backup_protocol::{
    validate_address, Invite, Job, JobSettings, RunState, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::error::{ApiError, ApiResult};
use super::{download, setup, Body, Client};
use crate::admin::{AdminError, Session, SESSION_LIFE_MS};
use crate::app::{App, Browsed};
use crate::attempts::Guesser;
use crate::browsers;
use crate::clock::now_ms;
use crate::jobs::RunFilter;
use crate::store::Search;
use crate::VERSION;

/// Another website cannot send this header without the server's consent, which it never gives.
const REQUEST_HEADER: &str = "x-hangar-backup";
/// The session's cookie over plain HTTP, which only a server on loopback may speak to browsers.
const COOKIE: &str = "hangar_backup_session";
/// Over HTTPS the browser keeps a cookie of this name only from an encrypted page, with `Secure`,
/// `Path=/` and no `Domain` (RFC 6265bis, cookie prefixes): neither a plain HTTP page nor another
/// host under the same domain can set or replace it. Cookies do not tell ports apart, so any
/// other HTTPS service on the same host name still receives it and can set or replace it;
/// `docs/self-hosting.md` therefore asks for a host name of its own.
const HOST_COOKIE: &str = "__Host-hangar_backup_session";
/// The known browser's cookie over HTTPS: kept only with `Secure`, so no plain HTTP page on the
/// host can plant cookies of this name that come first and hide the real one.
const SECURE_BROWSER_COOKIE: &str = "__Secure-hangar_backup_browser";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub protocol_version: u32,
}

pub fn router(app: &Arc<App>) -> Router<Arc<App>> {
    let signed_in = Router::new()
        .route("/logout", post(log_out))
        .route("/password", post(change_password))
        .route("/recovery-key", post(recovery_key))
        .route("/recovery-key/saved", post(recovery_key_saved))
        .route("/overview", get(overview))
        .route("/statistics", get(statistics))
        .route("/retention/resume", post(resume_retention))
        .route("/devices", get(devices))
        .route("/devices/{id}", patch(rename_device).delete(remove_device))
        .route("/enrollments", post(invite))
        .route("/downloads", get(setup::list))
        .route("/installers/{target}", post(setup::installer))
        .route("/devices/{id}/browse", post(browse))
        .route("/jobs", get(jobs))
        .route("/devices/{id}/jobs", post(create_job))
        .route("/jobs/{id}", put(change_job).delete(remove_job))
        .route("/jobs/{id}/run", post(run_job))
        .route("/runs", get(runs))
        .route("/runs/{id}", get(run))
        .route("/runs/{id}/cancel", post(cancel_run))
        .route("/snapshots/{id}", delete(remove_snapshot))
        .route("/snapshots/{id}/entries", get(folder))
        .route("/snapshots/{id}/search", get(search))
        .route("/snapshots/{id}/file", get(file))
        .route("/snapshots/{id}/restore", post(restore))
        .route("/snapshots/{id}/restore-image", post(restore_image))
        .route("/restores", get(restores))
        .route("/restores/{id}", get(restore_status))
        .route("/commands/{id}", get(command))
        .route("/commands/{id}/cancel", post(cancel_command))
        .route_layer(from_fn_with_state(app.clone(), require_session));
    Router::new()
        .route("/health", get(health))
        .route("/session", get(session))
        .route("/setup", post(set_up))
        .route("/login", post(log_in))
        .merge(signed_in)
        .layer(from_fn(require_header))
}

async fn require_header(request: Request, next: Next) -> Response {
    let reads = [Method::GET, Method::HEAD].contains(request.method());
    if !reads
        && request
            .headers()
            .get(REQUEST_HEADER)
            .is_none_or(|value| value != "1")
    {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "header",
            "the header `x-hangar-backup: 1` is missing",
        )
        .into_response();
    }
    next.run(request).await
}

async fn require_session(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let session = current_session(&app, request.headers()).await?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

/// Cookies of one name that are looked at; more are ignored, so nobody makes the server check a
/// long list.
const MAX_COOKIES: usize = 4;

fn cookie_values<'a>(headers: &'a HeaderMap, name: &'a str) -> impl Iterator<Item = &'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(move |(key, value)| (key == name).then_some(value))
        .take(MAX_COOKIES)
}

/// The name the session's cookie has on this server. Only this one is read: over HTTPS a cookie
/// without the prefix may come from a page that was not encrypted.
fn session_cookie(app: &App) -> &'static str {
    if app.is_https() {
        HOST_COOKIE
    } else {
        COOKIE
    }
}

fn browser_cookie(app: &App) -> &'static str {
    if app.is_https() {
        SECURE_BROWSER_COOKIE
    } else {
        browsers::COOKIE
    }
}

async fn current_session(app: &App, headers: &HeaderMap) -> Result<Session, AdminError> {
    // Without the prefix, over HTTP on loopback, one of the same name set for a longer path comes
    // first; it must not hide the real one.
    for token in cookie_values(headers, session_cookie(app)) {
        match app.admin.session(token, now_ms()).await {
            Err(AdminError::SignedOut) => {}
            found => return found,
        }
    }
    Err(AdminError::SignedOut)
}

fn cookie(app: &App, token: &str, seconds: i64) -> ApiResult<HeaderValue> {
    set_cookie(app, session_cookie(app), token, "/", seconds)
}

fn set_cookie(
    app: &App,
    name: &str,
    value: &str,
    path: &str,
    seconds: i64,
) -> ApiResult<HeaderValue> {
    let secure = if app.is_https() { "; Secure" } else { "" };
    let text = format!(
        "{name}={value}; Path={path}; Max-Age={seconds}; HttpOnly; SameSite=Strict{secure}"
    );
    let mut value = HeaderValue::from_str(&text).map_err(|_| AdminError::SignedOut)?;
    value.set_sensitive(true);
    Ok(value)
}

/// The browser's own cookie for the limit on guessing, new after each right password. Only the
/// routes below `/api/v1` see it.
async fn known_browser(app: &App) -> ApiResult<Option<HeaderValue>> {
    match app.admin.browser_cookie().await? {
        Some(value) => Ok(Some(set_cookie(
            app,
            browser_cookie(app),
            &value,
            "/api/v1",
            browsers::LIFE_SECONDS,
        )?)),
        None => Ok(None),
    }
}

/// No content, with the session's cookie when there is one, and the browser's.
async fn with_cookies(app: &App, session: Option<&str>) -> ApiResult<Response> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    if let Some(token) = session {
        headers.append(
            header::SET_COOKIE,
            cookie(app, token, SESSION_LIFE_MS / 1000)?,
        );
    }
    if let Some(browser) = known_browser(app).await? {
        headers.append(header::SET_COOKIE, browser);
    }
    // Versions before the prefixes set these over HTTPS as well. Their sessions ended with the
    // update (migration 0009); the browser need not go on sending them to every port of the host.
    if app.is_https() {
        headers.append(header::SET_COOKIE, set_cookie(app, COOKIE, "", "/", 0)?);
        let old_browser = set_cookie(app, browsers::COOKIE, "", "/api/v1", 0)?;
        headers.append(header::SET_COOKIE, old_browser);
    }
    Ok(response)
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

async fn health() -> Json<Health> {
    Json(Health {
        protocol_version: PROTOCOL_VERSION,
    })
}

async fn session(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<SessionInfo>> {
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
    }))
}

/// Runs a check of a password or code under the limit for guessing.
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
        Err(AdminError::WrongPassword | AdminError::WrongCode) => {}
        Err(_) => app.attempts.undo(guesser),
    }
    Ok(result?)
}

async fn set_up(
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

async fn log_in(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordRequest>,
) -> ApiResult<Response> {
    let guesser = guesser(&app, &headers, client).await?;
    let check = app.admin.log_in(Zeroizing::new(request.password), now_ms());
    let token = guarded(&app, guesser, check).await?;
    with_cookies(&app, Some(&token)).await
}

async fn log_out(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
) -> ApiResult<Response> {
    app.admin.log_out(session).await?;
    let cookie = cookie(&app, "", 0)?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn change_password(
    State(app): State<Arc<App>>,
    Extension(session): Extension<Session>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordChange>,
) -> ApiResult<Response> {
    let guesser = guesser(&app, &headers, client).await?;
    let (old, new) = (Zeroizing::new(request.old), Zeroizing::new(request.new));
    guarded(&app, guesser, app.admin.change_password(session, old, new)).await?;
    // Every earlier cookie of a browser belonged to the old password.
    with_cookies(&app, None).await
}

/// Asks for the password again: the key opens every backup for good.
async fn recovery_key(
    State(app): State<Arc<App>>,
    client: Client,
    headers: HeaderMap,
    Body(request): Body<PasswordRequest>,
) -> ApiResult<Json<RecoveryKey>> {
    let guesser = guesser(&app, &headers, client).await?;
    let check = app.admin.check_password(Zeroizing::new(request.password));
    guarded(&app, guesser, check).await?;
    Ok(Json(RecoveryKey {
        key: app.store.recovery_key().to_string(),
    }))
}

async fn recovery_key_saved(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    app.admin.set_recovery_key_saved().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn overview(State(app): State<Arc<App>>) -> ApiResult<Json<Overview>> {
    let mut overview = app.jobs.overview(now_ms()).await?;
    overview.waiting = app.commands.waiting().await?;
    for run in &mut overview.running {
        run.current_path = app.path(run);
    }
    overview.stored_bytes = app.stored_bytes(overview.latest.iter().map(|run| run.id).max());
    overview.sweep_blocked = app.sweep_blocked();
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

async fn devices(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<Device>>> {
    Ok(Json(app.devices.list(now_ms()).await?))
}

async fn rename_device(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<DeviceName>,
) -> ApiResult<StatusCode> {
    app.devices.rename(path?.0, &request.name).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_device(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let device = path?.0;
    app.devices.remove(device).await?;
    app.forget_device(device);
    // It must not return with a lost database. The next round tries again.
    if let Err(error) = app.store.drop_gone().await {
        eprintln!("error: removing the manifests of device {device}: {error}");
    }
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

/// What lies in a folder of the device, for choosing what to back up or where to restore to.
async fn browse(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(request): Body<BrowseRequest>,
) -> ApiResult<Json<BrowseResponse>> {
    match app.browse(path?.0, request.path).await? {
        Browsed::Folder(entries, more) => Ok(Json(BrowseResponse { entries, more })),
        Browsed::Refused => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_listed",
            "the device cannot list this folder",
        )),
        Browsed::Silent => Err(ApiError::new(
            StatusCode::GATEWAY_TIMEOUT,
            "silent",
            "the device does not answer",
        )),
    }
}

async fn invite(State(app): State<Arc<App>>, headers: HeaderMap) -> ApiResult<Json<Enrollment>> {
    let address = address(&app, &headers)?;
    let (code, expires_ms) = app.devices.invite(now_ms()).await?;
    let invite = Invite {
        address,
        code: code.to_string(),
        fingerprint: app.fingerprint,
    };
    Ok(Json(Enrollment {
        invite: invite.to_string(),
        expires_at: expires_ms / 1000,
    }))
}

/// Where the device finds the server: the set address, or the one the admin's browser used.
fn address(app: &App, headers: &HeaderMap) -> ApiResult<String> {
    if let Some(url) = &app.public_url {
        return Ok(url.clone());
    }
    let scheme = if app.tls { "https" } else { "http" };
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok());
    let address = format!("{scheme}://{}", host.unwrap_or_default());
    validate_address(&address).map_err(|_| {
        ApiError::new(
            StatusCode::CONFLICT,
            "address",
            "set HANGAR_BACKUP_PUBLIC_URL to the https:// address of this server",
        )
    })?;
    Ok(address)
}

async fn jobs(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<Job>>> {
    Ok(Json(app.jobs.list().await?))
}

async fn create_job(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(settings): Body<JobSettings>,
) -> ApiResult<Json<Job>> {
    let job = app.jobs.create(path?.0, settings).await?;
    app.changes.send_replace(());
    Ok(Json(job))
}

async fn change_job(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    Body(settings): Body<JobSettings>,
) -> ApiResult<StatusCode> {
    app.jobs.change(path?.0, &settings).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_job(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.jobs.remove(path?.0).await?;
    app.changes.send_replace(());
    Ok(StatusCode::NO_CONTENT)
}

async fn run_job(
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

async fn restores(State(app): State<Arc<App>>) -> ApiResult<Json<Vec<Restore>>> {
    let restores = app.commands.restores().await?;
    let restores = restores
        .into_iter()
        .map(|restore| with_progress(&app, restore));
    Ok(Json(restores.collect()))
}

async fn restore_status(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<Restore>> {
    let restore = app.commands.restore_of(path?.0).await?;
    Ok(Json(with_progress(&app, restore)))
}

async fn command(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<Json<CommandStatus>> {
    Ok(Json(app.commands.status(path?.0).await?))
}

async fn cancel_command(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    let id = path?.0;
    app.commands.cancel(id, now_ms()).await?;
    app.restores.forget_command(id);
    Ok(StatusCode::NO_CONTENT)
}

async fn resume_retention(State(app): State<Arc<App>>) -> ApiResult<StatusCode> {
    app.store.resume_retention().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_snapshot(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.store.delete_snapshot(path?.0).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Entries of a folder in one answer.
const FOLDER_ENTRIES: usize = 1000;

#[derive(Deserialize)]
struct FolderQuery {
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

async fn folder(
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
struct SearchQuery {
    q: String,
    path: Option<String>,
    after: Option<String>,
    limit: Option<usize>,
}

/// Looks through a whole snapshot for names that hold a text.
async fn search(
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
struct FileQuery {
    path: String,
}

async fn file(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> ApiResult<Response> {
    let entry = app.store.entry(path?.0, &query?.path).await?;
    Ok(download::answer(app, entry).await?)
}

async fn restore(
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

async fn restore_image(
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

#[derive(Deserialize)]
struct StatisticsQuery {
    days: u32,
    /// How far the clock of the browser is ahead of UTC.
    offset_minutes: i32,
}

async fn statistics(
    State(app): State<Arc<App>>,
    query: Result<Query<StatisticsQuery>, QueryRejection>,
) -> ApiResult<Json<Vec<DayFigures>>> {
    let Query(query) = query?;
    let figures = app
        .jobs
        .statistics(now_ms(), query.days, query.offset_minutes);
    Ok(Json(figures.await?))
}

#[derive(Deserialize)]
struct RunsQuery {
    device_id: Option<i64>,
    job_id: Option<i64>,
    before: Option<i64>,
    limit: Option<u32>,
}

async fn runs(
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

async fn run(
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
async fn cancel_run(
    State(app): State<Arc<App>>,
    path: Result<Path<i64>, PathRejection>,
) -> ApiResult<StatusCode> {
    app.store.cancel_run(path?.0).await?;
    Ok(StatusCode::NO_CONTENT)
}
