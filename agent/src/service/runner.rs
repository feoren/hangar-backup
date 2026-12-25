//! Works through the queue, one task after the other.

use super::parts;
use super::poll::deliver;
use super::restores::run_restore;
use super::state::{noted, Shared, Task, MAX_RUNS};
use crate::api::{Api, ApiError};
use crate::backup::{self, Order, RunError};
use crate::control::Control;
use crate::status::Outcome;
use crate::{log, running};
use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::ease::PausedBy;
use hangar_backup_protocol::RunState;
use jiff::Timestamp;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// Between two tries of a program after a backup that is still owed.
const OWED_RETRY: Duration = Duration::from_secs(5 * 60);
/// After an hour of them, one a day: a program that is broken must not run for ever.
const OWED_TRIES: u32 = 12;
const OWED_LATER: Duration = Duration::from_secs(24 * 60 * 60);

enum Begin {
    Now,
    /// The admin withdrew the order.
    Never,
    /// The server does not answer.
    Later,
}

/// Tells the server that an ordered backup begins.
async fn begin(
    api: &Api,
    shared: &Shared,
    shutdown: &watch::Receiver<bool>,
    fatal: &mpsc::UnboundedSender<ApiError>,
    command: i64,
) -> Begin {
    let control = Control::new(shutdown.clone());
    let told = api
        .command_result(command, &CommandResult::Done, &control)
        .await;
    let begin = match told {
        Ok(()) => Begin::Now,
        Err(error) if matches!(error.status(), Some(404 | 409)) => {
            log(format!("the order {command} was withdrawn"));
            Begin::Never
        }
        Err(ApiError::Removed) => {
            let _ = fatal.send(ApiError::Removed);
            Begin::Never
        }
        Err(error) => {
            log(format!(
                "the backup of order {command} has to wait: {error}"
            ));
            return Begin::Later;
        }
    };
    shared.state().working.retain(|id| *id != command);
    begin
}

pub(super) async fn runner(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
) {
    let mut stopped = shutdown.clone();
    // When the program after an unfinished backup is tried again.
    let (mut retry_at, mut failed) = (Instant::now(), 0);
    // Orders go first, so the server is heard before the first try, for a while.
    if running::to_run(&shared.dir) {
        let limit = api.timing().final_limit;
        let _ = tokio::time::timeout(limit, shared.wait_for_server(&shutdown)).await;
    }
    loop {
        parts::step(&shared.dir, parts::BACKUPS);
        if *shutdown.borrow() {
            return;
        }
        let Some(task) = shared.next() else {
            // With nothing to do, and between two backups, so it never starts what another one
            // has just stopped.
            if Instant::now() >= retry_at && running::to_run(&shared.dir) {
                let control = Control::new(shutdown.clone());
                if backup::run_owed(&shared.dir, &control, api.timing().owed_limit).await {
                    failed = 0;
                    retry_at = Instant::now() + OWED_RETRY;
                } else {
                    failed += 1;
                    let wait = match failed < OWED_TRIES {
                        true => OWED_RETRY,
                        false => OWED_LATER,
                    };
                    retry_at = Instant::now() + wait;
                }
                continue;
            }
            if shared.update_due() {
                let failed = tokio::select! {
                    failed = shared.upkeep.update(&api) => failed,
                    _ = stopped.wait_for(|stop| *stop) => return,
                };
                let Some((command, result)) = failed else {
                    // The program is replaced, or nothing was left to do.
                    if shared.upkeep.restarting() {
                        return;
                    }
                    continue;
                };
                deliver(&api, &shutdown, &fatal, command, &result).await;
                shared.state().working.retain(|id| *id != command);
                continue;
            }
            tokio::select! {
                () = shared.wake.notified() => {}
                () = tokio::time::sleep(OWED_RETRY) => {}
                _ = stopped.wait_for(|stop| *stop) => return,
            }
            continue;
        };
        let (job, order) = match task {
            Task::Backup(None, job, order) => (job, order),
            Task::Backup(Some(command), job, order) => {
                match begin(&api, &shared, &shutdown, &fatal, command).await {
                    Begin::Now => (job, order),
                    Begin::Never => {
                        shared.settle(order, true);
                        continue;
                    }
                    Begin::Later => {
                        if !shared.wait_for_server(&shutdown).await {
                            return;
                        }
                        shared.state().queue.push_front((Some(command), order));
                        continue;
                    }
                }
            }
            Task::Restore(command, order) => {
                run_restore(&api, &shared, &shutdown, &fatal, command, order).await;
                continue;
            }
        };
        log(format!("run of job {} starts", job.id));
        let _awake = shared.upkeep.awake_for_backup();
        let control = Control::new(shutdown.clone());
        // Before the server is asked: an order it has heard about is not given a second time.
        shared.note_running(&order, None);
        let begun = |run_id| {
            shared.note_running(&order, Some(run_id));
            shared.state().board.begin(&job);
        };
        let place = shared.connections().place(job.id);
        let dir = &shared.dir;
        let here = backup::Here {
            status_dir: &shared.status_dir,
            dir,
            place,
            pause: shared.pause.clone(),
        };
        shared.programs_run(&job);
        let ended = backup::execute(&api, &job, order, control, here, begun).await;
        shared.programs_run(&job);
        // It has just failed; the next try can wait.
        let after = job.settings.hooks.as_ref().and_then(|h| h.after.as_deref());
        if after.is_some_and(|name| running::failed_after(&shared.dir, name, &job.settings.name)) {
            retry_at = retry_at.max(Instant::now() + OWED_RETRY);
        }
        // Without the drive, or with paths left out for it, the drive is still owed its backup.
        let good = matches!(&ended, Ok(finished)
            if finished.state.has_snapshot() && finished.whole_drive);
        if good {
            let now = Timestamp::now().as_millisecond();
            noted(shared.connections().good(job.id, now));
        }
        // Ended for a pause, or one began just as the run was asked for: it is made later, and
        // that is no result and no broken off run.
        let later = match &ended {
            Ok(finished) => finished
                .paused
                .map(|by| (Some(finished.run_id), by, Instant::now())),
            // No program ran for it, so it does not matter whose pause it is.
            Err(RunError::Api(error)) if error.is_paused() => {
                let not_before = Instant::now() + api.timing().schedule_interval;
                Some((order.after, PausedBy::Admin, not_before))
            }
            // Another way out of the same pause: without the server it could not even be told.
            Err(RunError::BrokeOff {
                run_id,
                paused: Some(by),
                ..
            }) => Some((*run_id, *by, Instant::now())),
            Err(_) => None,
        };
        if let Some((after, by, not_before)) = later.filter(|_| !*shutdown.borrow()) {
            shared.state().board.end(&job, None);
            shared.after_pause(&job, Order { after, ..order }, by, not_before);
            continue;
        }
        // A backup that was complete before the agent stopped counts.
        let complete = matches!(&ended, Ok(finished) if finished.state.has_snapshot());
        let stopped = !complete && *shutdown.borrow();
        let result = match &ended {
            Ok(finished) if !stopped => Some(finished.state),
            Err(RunError::BrokeOff { .. }) if order.broken + 1 < MAX_RUNS => None,
            // Between two tries.
            Err(RunError::Api(error)) if error.is_cancelled() => Some(RunState::Cancelled),
            Err(RunError::Api(ApiError::Removed | ApiError::Halted(_))) => None,
            Err(_) if !stopped => Some(RunState::Failed),
            Ok(_) | Err(_) => None,
        };
        let outcome = result.map(|state| Outcome {
            state,
            kind: ended.as_ref().map_or(order.kind, |finished| finished.kind),
            stats: ended
                .as_ref()
                .map(|finished| finished.stats.clone())
                .unwrap_or_default(),
        });
        shared.state().board.end(&job, outcome);
        match ended {
            Ok(finished) => log(format!(
                "run {} ended: {:?}, {} files, {} bytes read, {} uploaded, {} skipped",
                finished.run_id,
                finished.state,
                finished.stats.files,
                finished.stats.bytes_read,
                finished.stats.bytes_uploaded,
                finished.stats.files_skipped
            )),
            Err(RunError::Api(ApiError::Removed)) => {
                let _ = fatal.send(ApiError::Removed);
            }
            Err(RunError::BrokeOff { run_id, error, .. }) if order.broken + 1 < MAX_RUNS => {
                log(format!(
                    "run of job {} broke off and starts again once the server answers: {error}",
                    job.id
                ));
                let again = Order {
                    after: run_id,
                    broken: order.broken + 1,
                    ..order
                };
                // The run that broke off may still be open at the server.
                shared.note_running(&again, run_id);
                if !shared.wait_for_server(&shutdown).await {
                    return;
                }
                let mut state = shared.state();
                // Whoever can take the network away must not run the programs again with it.
                if let Some(until) = state.programs_rest(&job, Instant::now()) {
                    shared.note_later(&again);
                    running::clear(&shared.dir);
                    state.after_pause.push((until, again));
                } else {
                    state.queue.push_front((None, again));
                }
                continue;
            }
            Err(error) => log(format!("run of job {} failed: {error}", job.id)),
        }
        // Stopped in the middle: the note stays for the next start.
        if !stopped {
            running::clear(&shared.dir);
        }
        shared.settle(order, stopped);
    }
}
