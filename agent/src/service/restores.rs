//! Carries out a restore from the queue.

use super::poll::deliver;
use super::state::{Restoring, Shared};
use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::disks::notes::Notes;
use crate::system::own_places;
use crate::{image_restore, log, restore, trial};
use hangar_backup_protocol::agent::CommandResult;
use tokio::sync::{mpsc, watch};

pub(super) async fn run_restore(
    api: &Api,
    shared: &Shared,
    shutdown: &watch::Receiver<bool>,
    fatal: &mpsc::UnboundedSender<ApiError>,
    command: i64,
    order: Restoring,
) {
    log(format!("restore {command} starts"));
    let control = Control::new(shutdown.clone());
    let places = own_places(&shared.dir, &shared.status_dir);
    let lane = &shared.restoring;
    let notes = Notes::new(&shared.dir, &shared.origin);
    let whole_disk = matches!(&order, Restoring::Image(order) if order.disk.is_some());
    let ended = match order {
        Restoring::Files(order) => {
            restore::execute(api, command, order, control, places, lane).await
        }
        Restoring::Trial(order) => {
            let dir = shared.dir.clone();
            trial::execute(api, command, order, control, dir, lane).await
        }
        Restoring::Image(order) => {
            image_restore::execute(api, command, order, control, places, notes.clone()).await
        }
    };
    match ended {
        Ok(Some(result)) => {
            log(match &result {
                CommandResult::Restored {
                    files,
                    bytes,
                    kept,
                    failed,
                    ..
                } => format!(
                    "restore {command} ended: {files} files, {bytes} bytes, {kept} kept, {failed} failed"
                ),
                _ => format!("restore {command} failed"),
            });
            if whole_disk {
                if let Err(error) = notes.answer(command, &result) {
                    log(format!(
                        "the end of restore {command} cannot be noted: {error}"
                    ));
                }
            }
            if deliver(api, shutdown, fatal, command, &result).await {
                forget_disk_order(shared, command);
            } else {
                shared.state().undelivered.insert(command, result);
            }
        }
        Ok(None) => log(format!("restore {command} was stopped")),
        Err(error) => {
            let _ = fatal.send(error);
        }
    }
    shared.state().working.retain(|id| *id != command);
}

pub(super) fn forget_disk_order(shared: &Shared, command: i64) {
    if let Err(error) = Notes::new(&shared.dir, &shared.origin).forget(command) {
        log(format!("the note of command {command} stays: {error}"));
    }
}
