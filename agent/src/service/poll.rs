//! Polls the server, takes in its commands and hands back their results.

use super::lookups::{browse, cover, list_disks, list_folders, measure};
use super::parts;
use super::reach::Reach;
use super::restores::forget_disk_order;
use super::state::{Restoring, Shared};
use super::timetable::conditions;
use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::trial::Trial;
use crate::{hooks, log, power};
use hangar_backup_protocol::agent::{Action, Command, CommandResult};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use tokio::sync::{mpsc, watch};

impl Shared {
    /// Until the server has answered a poll; `false` when the agent stops first.
    pub(super) async fn wait_for_server(&self, shutdown: &watch::Receiver<bool>) -> bool {
        let (mut answered, mut stopped) = (self.answered.subscribe(), shutdown.clone());
        tokio::select! {
            _ = answered.changed() => true,
            _ = stopped.wait_for(|stop| *stop) => false,
        }
    }
}

pub(super) async fn poll_loop(
    api: &Api,
    shared: &Arc<Shared>,
    mut reach: Reach,
    shutdown: &watch::Receiver<bool>,
    fatal: &mut mpsc::UnboundedReceiver<ApiError>,
    fatal_sender: &mpsc::UnboundedSender<ApiError>,
) -> Result<(), ApiError> {
    let timing = *api.timing();
    let mut revision = 0;
    let mut error_wait = timing.poll_error_first;
    let mut stopped = shutdown.clone();
    loop {
        parts::step(&shared.dir, parts::POLLING);
        let started = Instant::now();
        let working = shared.state().working.clone();
        if shared.refetch.swap(false, Ordering::Relaxed) {
            revision = 0;
        }
        let polled = tokio::select! {
            polled = api.poll(revision, &working) => polled,
            _ = stopped.wait_for(|stop| *stop) => return Ok(()),
            Some(error) = fatal.recv() => return Err(error),
            () = shared.upkeep.restart_asked() => return Ok(()),
        };
        let pause = match polled {
            Ok(response) => {
                error_wait = timing.poll_error_first;
                shared.upkeep.confirm(&shared.dir, api);
                if let Some(config) = response.config {
                    revision = config.revision;
                    let rate = config.limits.is_valid();
                    api.limit_upload(config.limits.upload_kib_per_second.filter(|_| rate));
                    api.send_reasons(config.takes_reasons);
                    api.send_expected(config.takes_expected);
                    shared.set_limits(config.limits);
                    shared.upkeep.set_wake(config.wake);
                    let server_now = api.server_now_ms();
                    shared
                        .pause
                        .apply(config.takes_pause, config.pause, server_now);
                    shared.show_pause(&mut shared.state());
                    // Before anything of the schedule can begin.
                    if !shared.state().named {
                        let now = conditions(config.limits).await;
                        shared.hold(power::holds(config.limits, now));
                    }
                    shared.set_jobs(config.jobs);
                    shared.resume(api, shutdown).await;
                    shared.wake.notify_one();
                }
                for command in response.commands {
                    answer(api, shared, shutdown, fatal_sender, command).await;
                }
                shared.answered.send_replace(());
                let link = reach.answered().await;
                shared.state().board.set_link(link);
                // Also when commands come that were all taken before: no busy loop.
                timing.poll_min_gap.checked_sub(started.elapsed())
            }
            Err(ApiError::Removed) => return Err(ApiError::Removed),
            Err(ApiError::Protocol) => {
                log(
                    "the server and this agent speak different protocols; one needs an update"
                        .into(),
                );
                // It answers; what is late for it is the schedule's to tell.
                let link = reach.answered().await;
                shared.state().board.set_link(link);
                Some(timing.protocol_wait)
            }
            Err(error) => {
                log(format!("poll failed: {error}"));
                let link = reach.failed(SystemTime::now());
                shared.state().board.set_link(link);
                let wait = error_wait;
                error_wait = (error_wait * 2).min(timing.poll_error_max);
                Some(wait)
            }
        };
        if let Some(pause) = pause {
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                _ = stopped.wait_for(|stop| *stop) => return Ok(()),
                Some(error) = fatal.recv() => return Err(error),
                () = shared.upkeep.restart_asked() => return Ok(()),
            }
        }
    }
}

async fn answer(
    api: &Api,
    shared: &Arc<Shared>,
    shutdown: &watch::Receiver<bool>,
    fatal: &mpsc::UnboundedSender<ApiError>,
    command: Command,
) {
    let result = match command.action {
        Action::RunJob { job_id, kind } => shared.enqueue(command.id, job_id, kind),
        Action::Restore(order) => shared.enqueue_restore(command.id, Restoring::Files(order)),
        Action::RestoreImage(order) => shared.enqueue_restore(command.id, Restoring::Image(order)),
        Action::ListHooks => {
            let dir = shared.dir.clone();
            let listed = tokio::task::spawn_blocking(move || hooks::list(&dir)).await;
            listed.ok()
        }
        Action::TryRestore {
            snapshot_id,
            paths,
            platform,
        } => {
            let trial = Trial {
                snapshot_id,
                paths,
                platform,
            };
            shared.enqueue_restore(command.id, Restoring::Trial(trial))
        }
        Action::UpdateAgent { version } => shared.order_update(command.id, version),
        Action::ListFolders => {
            // On its own, like browsing: asking every profile may take a while.
            let mut state = shared.state();
            if !state.working.contains(&command.id) {
                state.working.push(command.id);
                tokio::spawn(list_folders(
                    api.clone(),
                    shared.clone(),
                    shutdown.clone(),
                    fatal.clone(),
                    command.id,
                ));
            }
            None
        }
        Action::ListDisks => {
            // On its own, like browsing: a disk that does not answer takes a while.
            let mut state = shared.state();
            if !state.working.contains(&command.id) {
                state.working.push(command.id);
                tokio::spawn(list_disks(
                    api.clone(),
                    shared.clone(),
                    shutdown.clone(),
                    fatal.clone(),
                    command.id,
                ));
            }
            None
        }
        Action::Measure { request } => {
            let mut state = shared.state();
            if !state.working.contains(&command.id) {
                state.working.push(command.id);
                tokio::spawn(measure(
                    api.clone(),
                    shared.clone(),
                    shutdown.clone(),
                    fatal.clone(),
                    command.id,
                    request,
                ));
            }
            None
        }
        Action::Cover { path } => {
            let mut state = shared.state();
            if !state.working.contains(&command.id) {
                state.working.push(command.id);
                tokio::spawn(cover(
                    api.clone(),
                    shared.clone(),
                    shutdown.clone(),
                    fatal.clone(),
                    command.id,
                    path,
                ));
            }
            None
        }
        Action::Browse { path } => {
            // On its own: a slow drive must not keep the agent from asking the server.
            let mut state = shared.state();
            if !state.working.contains(&command.id) {
                state.working.push(command.id);
                tokio::spawn(browse(
                    api.clone(),
                    shared.clone(),
                    shutdown.clone(),
                    fatal.clone(),
                    command.id,
                    path,
                ));
            }
            None
        }
    };
    if let Some(result) = result {
        if deliver(api, shutdown, fatal, command.id, &result).await {
            shared.state().undelivered.remove(&command.id);
            shared.upkeep.answered(&shared.dir, command.id);
            forget_disk_order(shared, command.id);
        }
    }
}

/// `false` when the server did not get the result.
pub(super) async fn deliver(
    api: &Api,
    shutdown: &watch::Receiver<bool>,
    fatal: &mpsc::UnboundedSender<ApiError>,
    command: i64,
    result: &CommandResult,
) -> bool {
    let control = Control::new(shutdown.clone());
    match api.command_result(command, result, &control).await {
        Ok(()) => return true,
        // Nobody asks for it any more.
        Err(error) if error.status() == Some(404) => return true,
        Err(ApiError::Halted(_)) => {}
        Err(ApiError::Removed) => {
            let _ = fatal.send(ApiError::Removed);
        }
        Err(error) => log(format!(
            "the result of command {command} was not delivered: {error}"
        )),
    }
    false
}
