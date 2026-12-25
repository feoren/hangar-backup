//! `/api/v1`: the web interface.

mod confirming;
mod cookies;
mod devices;
mod exports;
mod image_files;
mod jobs;
mod measure;
mod members;
mod overview;
mod passkeys;
mod rescue;
mod shares;
mod sign_in;
mod snapshots;
mod upkeep;
mod watch;
mod who;

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use hangar_backup_protocol::PROTOCOL_VERSION;
use serde::{Deserialize, Serialize};

use super::error::ApiError;
use super::setup;
use crate::app::App;
use devices::{
    ask_folders, browse, detach, devices, go_on, hide_folders, hooks, invite, pause, remove_device,
    rename_device, set_limits, set_quota, set_wake, suggestions, update, versions,
};
use jobs::{
    cancel_command, cancel_run, change_job, command, create_job, jobs, large, move_jobs,
    remove_job, restore_status, restores, run, run_job, runs, save_trials, trials, try_job,
};
use members::{
    activity, add_member, change_member, disable_member_factor, invite_member, join, lock_member,
    members, remove_member,
};
use overview::{overview, resume_retention, statistics, storage};
use rescue::{disks, end_rescue, make_rescue_code};
use sign_in::{
    begin_second_factor, change_password, confirm_second_factor, disable_second_factor, log_in,
    log_out, recovery_key, recovery_key_saved, second_factor, session, set_up, ticket,
};
use snapshots::{
    changes, device_search, file, folder, in_turn, keep, preview, release, remove_snapshot,
    remove_snapshots, restore, restore_image, search, zip,
};
use upkeep::{
    dismiss_concern, drill, drill_key, drill_step, save_drill, save_server_update, server_update,
    set_look,
};
use watch::{
    check, copy, dismiss_alarm, lock, notices, prepare_copy, save_check, save_copy, save_notices,
    set_lock, start_check, start_copy, test_notices, test_weekly, withdraw_lowering,
};
use who::{require_admin, require_admin_or_ticket, require_session, require_session_or_ticket};

/// Another website cannot send this header without the server's consent, which it never gives.
const REQUEST_HEADER: &str = "x-hangar-backup";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub protocol_version: u32,
}

/// On a full disk nothing could be signed in to or deleted, see [`crate::store::Store::release_ballast`].
async fn free_room(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    app.store.release_ballast();
    next.run(request).await
}

pub fn router(app: &Arc<App>) -> Router<Arc<App>> {
    // For members as well. Each handler passes on the person whose devices count; the test
    // `every_route_is_open_or_closed_to_members` knows every line.
    let lists = Router::new()
        .route("/devices/{id}/search", get(device_search))
        .route("/devices/{id}/versions", get(versions))
        .route("/snapshots/{id}/entries", get(folder))
        .route("/snapshots/{id}/search", get(search))
        .route("/snapshots/{id}/changes", get(changes))
        .route_layer(from_fn_with_state(app.clone(), in_turn));
    // What the browser loads by itself, without the secret of the page; `tickets` lists the same.
    let loaded = Router::new()
        .route("/snapshots/{id}/file", get(file))
        .route("/snapshots/{id}/preview", get(preview))
        .route("/snapshots/{id}/zip", get(zip))
        .route_layer(from_fn_with_state(app.clone(), require_session_or_ticket));
    let loaded_closed = Router::new()
        .route("/snapshots/{id}/image/file", get(image_files::file))
        .route("/snapshots/{id}/image/zip", get(image_files::zip))
        .route_layer(from_fn_with_state(app.clone(), require_admin_or_ticket));
    let shared = Router::new()
        .merge(lists)
        .route("/tickets", post(ticket))
        .route("/password", post(change_password))
        .route("/overview", get(overview))
        .route("/devices", get(devices))
        .route("/jobs", get(jobs))
        .route("/runs", get(runs))
        .route("/runs/{id}", get(run))
        .route("/second-factor", get(second_factor))
        .route("/second-factor/begin", post(begin_second_factor))
        .route("/second-factor/confirm", post(confirm_second_factor))
        .route("/second-factor/disable", post(disable_second_factor))
        .route("/passkeys", get(passkeys::list).post(passkeys::save))
        .route("/passkeys/begin", post(passkeys::begin))
        .route("/passkeys/{id}", delete(passkeys::remove))
        .route("/snapshots/{id}/restore", post(restore))
        .route("/restores", get(restores))
        .route("/restores/{id}", get(restore_status))
        .route("/commands/{id}", get(command))
        .route("/commands/{id}/cancel", post(cancel_command))
        .route_layer(from_fn_with_state(app.clone(), require_session));
    let closed = Router::new()
        .route("/recovery-key", post(recovery_key))
        .route("/recovery-key/saved", post(recovery_key_saved))
        .route("/statistics", get(statistics))
        .route("/retention/resume", post(resume_retention))
        .route("/devices/{id}", patch(rename_device).delete(remove_device))
        .route("/devices/{id}/access", delete(detach))
        .route("/lock", get(lock).put(set_lock))
        .route("/lock/lowering", delete(withdraw_lowering))
        .route("/enrollments", post(invite))
        .route("/downloads", get(setup::list))
        .route("/installers/{target}", post(setup::installer))
        .route("/devices/{id}/browse", post(browse))
        .route("/devices/{id}/jobs", post(create_job))
        .route("/jobs/{id}", put(change_job).delete(remove_job))
        .route("/jobs/{id}/run", post(run_job))
        .route("/jobs/{id}/trial", post(try_job))
        .route(
            "/jobs/{id}/large",
            get(large).route_layer(from_fn_with_state(app.clone(), in_turn)),
        )
        .route("/trials", get(trials).put(save_trials))
        .route("/devices/{id}/move", post(move_jobs))
        .route("/runs/{id}/cancel", post(cancel_run))
        .route("/notices", get(notices).put(save_notices))
        .route("/notices/test", post(test_notices))
        .route("/notices/weekly/test", post(test_weekly))
        .route("/check", get(check).put(save_check))
        .route("/check/start", post(start_check))
        .route("/copy", get(copy).put(save_copy))
        .route("/copy/prepare", post(prepare_copy))
        .route("/copy/start", post(start_copy))
        .route("/statistics/storage", get(storage))
        .route("/alarms/{id}/dismiss", post(dismiss_alarm))
        .route("/devices/{id}/limits", put(set_limits))
        .route("/devices/{id}/pause", put(pause).delete(go_on))
        .route("/devices/{id}/wake", put(set_wake))
        .route("/devices/{id}/quota", put(set_quota))
        .route("/devices/{id}/update", post(update))
        .route("/devices/{id}/hooks", post(hooks))
        .route("/devices/{id}/disks", post(disks))
        .route(
            "/devices/{id}/rescue",
            post(make_rescue_code).delete(end_rescue),
        )
        .route(
            "/devices/{id}/suggestions",
            get(suggestions).post(ask_folders),
        )
        .route("/devices/{id}/suggestions/hidden", put(hide_folders))
        .route("/snapshots/delete", post(remove_snapshots))
        .route("/snapshots/{id}/keep", put(keep).delete(release))
        .route("/snapshots/{id}", delete(remove_snapshot))
        .route("/snapshots/{id}/restore-image", post(restore_image))
        .route(
            "/snapshots/{id}/image/partitions",
            get(image_files::partitions),
        )
        .route("/snapshots/{id}/image/entries", get(image_files::entries))
        .route(
            "/snapshots/{id}/shares",
            post(shares::create).route_layer(from_fn_with_state(app.clone(), in_turn)),
        )
        .route(
            "/snapshots/{id}/exports",
            post(exports::prepare).route_layer(from_fn_with_state(app.clone(), in_turn)),
        )
        .route("/shares", get(shares::list))
        .route("/shares/{id}", delete(shares::end))
        .route("/members", get(members).post(add_member))
        .route("/members/{id}", put(change_member).delete(remove_member))
        .route("/members/{id}/invite", post(invite_member))
        .route("/members/{id}/locked", put(lock_member))
        .route(
            "/members/{id}/second-factor/disable",
            post(disable_member_factor),
        )
        .route("/activity", get(activity))
        .route("/drill", get(drill).put(save_drill))
        .route("/drill/steps", post(drill_step))
        .route("/drill/key", post(drill_key))
        .route("/concerns/{id}/dismiss", post(dismiss_concern))
        .route("/server-update", get(server_update).put(save_server_update))
        .route("/devices/{id}/look", put(set_look))
        .route_layer(from_fn_with_state(app.clone(), require_admin));
    Router::new()
        .route("/health", get(health))
        .route("/session", get(session))
        .route("/setup", post(set_up))
        .route("/login", post(log_in))
        .route("/join", post(join))
        .route("/passkeys/challenge", post(passkeys::challenge))
        .route("/passkeys/login", post(passkeys::log_in))
        // Asks for the secret of the page itself: it works without the session's cookie.
        .route("/logout", post(log_out))
        // Asks for its ticket and the cookie itself.
        .route("/exports/{ticket}", get(exports::load))
        .merge(loaded)
        .merge(loaded_closed)
        .merge(shared)
        .merge(closed)
        .layer(from_fn(require_header))
        // Before anything is written, signing in above all.
        .layer(from_fn_with_state(app.clone(), free_room))
}

/// What waits for a device to look through folders; it has a longer deadline than the rest.
pub(super) fn asking(app: &Arc<App>) -> Router<Arc<App>> {
    Router::new()
        .route("/devices/{id}/measure", post(measure::measure))
        .route("/devices/{id}/cover", post(measure::cover))
        .route_layer(from_fn_with_state(app.clone(), require_admin))
        .layer(from_fn(require_header))
        .layer(from_fn_with_state(app.clone(), free_room))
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

async fn health() -> Json<Health> {
    Json(Health {
        protocol_version: PROTOCOL_VERSION,
    })
}
