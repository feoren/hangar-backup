//! Commands that only look at the computer. Each runs on its own, as a drive may not answer.

use super::poll::deliver;
use super::state::Shared;
use crate::api::{Api, ApiError};
use crate::place::Private;
use crate::shared::Said;
use crate::system::private_folders;
use crate::{browse, drives, folders};
use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::reason;
use std::sync::Arc;
use std::time::Duration;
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
