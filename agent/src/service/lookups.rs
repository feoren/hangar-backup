//! Commands that only look at the computer. Each runs on its own, as a drive may not answer.

use super::poll::deliver;
use super::state::Shared;
use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::place::Private;
use crate::shared::Said;
use crate::system::private_folders;
use crate::walk::Stopped;
use crate::{browse, drives, folders, survey};
use hangar_backup_protocol::agent::{CommandResult, CoverPage};
use hangar_backup_protocol::measure::MeasureRequest;
use hangar_backup_protocol::{reason, validate_path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// Questions for the folders that may be open at once, hanging ones counted.
pub(super) const MAX_LISTING: usize = 2;

/// Runs `work`, which asks the system about drives, off the runtime. `None` when it does not end
/// within `limit`, or when too many of its `lane` still wait: behind a dead drive a thread stays
/// for good, so many are left there, and no more.
pub(super) async fn bounded<T: Send + 'static>(
    lane: &Arc<()>,
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    if Arc::strong_count(lane) > MAX_LISTING {
        return None;
    }
    let held = lane.clone();
    let done = tokio::task::spawn_blocking(move || {
        let _held = held;
        work()
    });
    tokio::time::timeout(limit, done).await.ok()?.ok()
}

/// What is told when the computer gives no answer.
fn unanswered(text: &str) -> CommandResult {
    Said::about(reason::AGENT_FAILED, text, text).failed()
}

pub(super) async fn list_disks(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
    command: i64,
) {
    let limit = api.timing().listing_limit;
    let listed = bounded(&shared.disk_listing, limit, || CommandResult::Disks {
        disks: crate::disks::list(),
    });
    let result = listed
        .await
        .unwrap_or_else(|| unanswered("The computer does not answer what disks it has."));
    deliver(&api, &shutdown, &fatal, command, &result).await;
    shared.state().working.retain(|id| *id != command);
}

pub(super) async fn list_folders(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
    command: i64,
) {
    let dir = shared.dir.clone();
    let limit = api.timing().listing_limit;
    let listed = bounded(&shared.listing, limit, move || CommandResult::Folders {
        folders: folders::known(&dir),
        drives: drives::list(),
    });
    let result = listed.await.unwrap_or_else(|| {
        unanswered("The computer does not answer what folders and drives it has.")
    });
    deliver(&api, &shutdown, &fatal, command, &result).await;
    shared.state().working.retain(|id| *id != command);
}

pub(super) async fn browse(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
    command: i64,
    path: Option<String>,
) {
    let folders = private_folders(&shared.dir, &shared.status_dir);
    let limit = api.timing().listing_limit;
    // Without knowing the agent's own folders nothing of them may be shown.
    let listed = bounded(&shared.browsing, limit, move || {
        match Private::new(&folders) {
            Ok(private) => browse::list(path.as_deref(), &private),
            Err(error) => unanswered(&format!("The agent's own folders cannot be told: {error}.")),
        }
    });
    let result = listed
        .await
        .unwrap_or_else(|| unanswered("The computer does not answer what the folder holds."));
    deliver(&api, &shutdown, &fatal, command, &result).await;
    shared.state().working.retain(|id| *id != command);
}

/// The server's paths are not to be trusted.
fn unusable() -> CommandResult {
    let text = "The path cannot be looked at.";
    Said::about(reason::FILE_UNREADABLE, text, text).failed()
}

pub(super) async fn measure(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
    command: i64,
    request: MeasureRequest,
) {
    let result = measured(&api, &shared, &shutdown, request).await;
    deliver(&api, &shutdown, &fatal, command, &result).await;
    shared.state().working.retain(|id| *id != command);
}

async fn measured(
    api: &Api,
    shared: &Arc<Shared>,
    shutdown: &watch::Receiver<bool>,
    request: MeasureRequest,
) -> CommandResult {
    if !request.paths.iter().all(|path| validate_path(path).is_ok()) {
        return unusable();
    }
    let folders = private_folders(&shared.dir, &shared.status_dir);
    let limit = api.timing().measure_limit;
    let answer = Arc::new(Mutex::new(survey::nothing_measured(&request)));
    let began = Arc::new(AtomicBool::new(false));
    let (counted, started, stopped) = (answer.clone(), began.clone(), shutdown.clone());
    let walk = bounded(&shared.measuring, limit + limit / 6, move || {
        started.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + limit;
        match Private::new(&folders) {
            Ok(private) => {
                let halted = || Instant::now() >= deadline || *stopped.borrow();
                survey::measure(&request, &private, &counted, &halted);
                None
            }
            Err(error) => Some(unanswered(&format!(
                "The agent's own folders cannot be told: {error}."
            ))),
        }
    })
    .await;
    match walk {
        Some(Some(failed)) => failed,
        // Also behind a dead drive what was counted until then is an answer, and says it is a part.
        _ if began.load(Ordering::Relaxed) => CommandResult::Measured {
            answer: answer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        },
        _ => unanswered("The computer does not answer what the folders hold."),
    }
}

pub(super) async fn cover(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
    command: i64,
    path: String,
) {
    let result = covered(&api, &shared, &shutdown, command, path).await;
    deliver(&api, &shutdown, &fatal, command, &result).await;
    shared.state().working.retain(|id| *id != command);
}

async fn covered(
    api: &Api,
    shared: &Arc<Shared>,
    shutdown: &watch::Receiver<bool>,
    command: i64,
    path: String,
) -> CommandResult {
    if validate_path(&path).is_err() {
        return unusable();
    }
    // A path that is not there must not read as a folder with nothing left to back up.
    let system = crate::paths::to_system(&path);
    let there = bounded(&shared.measuring, api.timing().listing_limit, move || {
        std::fs::symlink_metadata(system).is_ok()
    });
    if there.await != Some(true) {
        let text = "The folder or file is not there or cannot be looked at.";
        return Said::about(reason::PATH_MISSING, text, text).failed();
    }
    let folders = private_folders(&shared.dir, &shared.status_dir);
    let limit = api.timing().measure_limit;
    let (pages, mut queue) = mpsc::channel(2);
    let stopped = shutdown.clone();
    let lane = shared.measuring.clone();
    let walk = tokio::task::spawn_blocking(move || {
        let _held = lane;
        let deadline = Instant::now() + limit;
        let private = Private::new(&folders).ok()?;
        let halted = || Instant::now() >= deadline || *stopped.borrow() || pages.is_closed();
        let mut send = |entries| {
            pages
                .blocking_send(CoverPage { entries })
                .map_err(|_| Stopped)
        };
        Some(survey::list(&path, &private, &mut send, &halted))
    });
    let control = Control::new(shutdown.clone());
    let sending = async {
        while let Some(page) = queue.recv().await {
            // Nobody waits any more, or the line is gone: the walk ends with its next page.
            if api.listing(command, &page, &control).await.is_err() {
                return false;
            }
        }
        true
    };
    // A walk behind a dead drive is left behind, as for browsing.
    let waited = limit + limit / 6;
    let sent = tokio::time::timeout(waited, sending).await.unwrap_or(false);
    drop(queue);
    let listed = tokio::time::timeout(api.timing().final_limit, walk).await;
    match listed {
        Ok(Ok(Some(listed))) => CommandResult::Covered {
            unreadable: listed.unreadable,
            partial: listed.partial || !sent,
        },
        Ok(Ok(None) | Err(_)) => unanswered("The computer cannot look through the folder."),
        Err(_) => CommandResult::Covered {
            unreadable: 0,
            partial: true,
        },
    }
}
