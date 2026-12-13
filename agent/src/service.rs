//! `run`: polls the server, answers its commands and works through the queue of backup runs, one
//! after the other.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use hangar_backup_protocol::agent::{Action, Command, CommandResult};
use hangar_backup_protocol::{BackupKind, Job};
use tokio::sync::{mpsc, watch, Notify};

use crate::access::{Access, AccessError};
use crate::api::{Api, ApiError};
use crate::backup::{self, RunError};
use crate::control::Control;
use crate::{log, Settings};

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error("{0}")]
    Access(#[from] AccessError),
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("another agent is already running with this folder; stop it first")]
    Running,
    #[error("the agent's folder cannot be used: {0}")]
    Folder(#[from] std::io::Error),
}

/// Holds the lock of the agent's folder for as long as it lives: two agents with the same access
/// would answer each other's commands and start every run twice.
fn lock_folder(dir: &std::path::Path) -> Result<std::fs::File, ServiceError> {
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("agent.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(ServiceError::Running),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[derive(Default)]
struct State {
    jobs: Vec<Job>,
    queue: VecDeque<(i64, BackupKind)>,
    /// The last commands taken: one whose answer got lost comes again and must not count twice.
    taken: VecDeque<i64>,
}

const MAX_TAKEN: usize = 1000;

struct Shared {
    state: Mutex<State>,
    wake: Notify,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a job into the queue unless it waits there already. One that runs is taken all the
    /// same: the server only orders it when the run is over there, whatever this side thinks.
    fn enqueue(&self, command: i64, job_id: i64, kind: BackupKind) -> CommandResult {
        let mut state = self.state();
        if !state.jobs.iter().any(|job| job.id == job_id) {
            return CommandResult::Failed {
                message: "Unknown job.".into(),
            };
        }
        if state.taken.contains(&command) {
            return CommandResult::Done;
        }
        state.taken.push_back(command);
        if state.taken.len() > MAX_TAKEN {
            state.taken.pop_front();
        }
        if !state.queue.iter().any(|(id, _)| *id == job_id) {
            state.queue.push_back((job_id, kind));
            self.wake.notify_one();
        }
        CommandResult::Done
    }

    fn next(&self) -> Option<(Job, BackupKind)> {
        let mut state = self.state();
        while let Some((job_id, kind)) = state.queue.pop_front() {
            if let Some(job) = state.jobs.iter().find(|job| job.id == job_id).cloned() {
                return Some((job, kind));
            }
        }
        None
    }
}

/// Polls until `stop` is ready, then ends the running backup as failed and returns. Ends early
/// with an error when the server no longer knows the device.
pub async fn run(
    settings: &Settings,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), ServiceError> {
    let access = Access::load(&settings.dir)?;
    let _lock = lock_folder(&settings.dir)?;
    let timing = settings.timing;
    let api = Api::new(
        &access.address,
        access.fingerprint,
        Some(access.token),
        timing,
    )?;
    let (stop_sender, shutdown) = watch::channel(false);
    let stop_sender = std::sync::Arc::new(stop_sender);
    let forward = stop_sender.clone();
    let watcher = tokio::spawn(async move {
        stop.await;
        forward.send_replace(true);
    });
    let shared = std::sync::Arc::new(Shared {
        state: Mutex::new(State::default()),
        wake: Notify::new(),
    });
    let (fatal_sender, mut fatal) = mpsc::unbounded_channel();
    let runner = tokio::spawn(runner(
        api.clone(),
        shared.clone(),
        shutdown.clone(),
        fatal_sender.clone(),
    ));
    log(format!(
        "connected as device {} to {}",
        access.device_id, access.address
    ));

    let result = poll_loop(&api, &shared, &shutdown, &mut fatal, &fatal_sender).await;
    // Whatever ended the polling, the runner ends too; a run in progress is told to stop.
    stop_sender.send_replace(true);
    let _ = runner.await;
    watcher.abort();
    result.map_err(ServiceError::from)
}

async fn poll_loop(
    api: &Api,
    shared: &Shared,
    shutdown: &watch::Receiver<bool>,
    fatal: &mut mpsc::UnboundedReceiver<ApiError>,
    fatal_sender: &mpsc::UnboundedSender<ApiError>,
) -> Result<(), ApiError> {
    let timing = *api.timing();
    let mut revision = 0;
    let mut error_wait = timing.poll_error_first;
    let mut stopped = shutdown.clone();
    loop {
        let started = Instant::now();
        let polled = tokio::select! {
            polled = api.poll(revision) => polled,
            _ = stopped.wait_for(|stop| *stop) => return Ok(()),
            Some(error) = fatal.recv() => return Err(error),
        };
        let pause = match polled {
            Ok(response) => {
                error_wait = timing.poll_error_first;
                if let Some(config) = response.config {
                    revision = config.revision;
                    shared.state().jobs = config.jobs;
                }
                for command in response.commands {
                    answer(api, shared, shutdown, fatal_sender, command).await;
                }
                // Also when commands come that were all taken before: no busy loop.
                timing.poll_min_gap.checked_sub(started.elapsed())
            }
            Err(ApiError::Removed) => return Err(ApiError::Removed),
            Err(ApiError::Protocol) => {
                log(
                    "the server and this agent speak different protocols; one needs an update"
                        .into(),
                );
                Some(timing.protocol_wait)
            }
            Err(error) => {
                log(format!("poll failed: {error}"));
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
            }
        }
    }
}

async fn answer(
    api: &Api,
    shared: &Shared,
    shutdown: &watch::Receiver<bool>,
    fatal: &mpsc::UnboundedSender<ApiError>,
    command: Command,
) {
    let result = match command.action {
        Action::RunJob { job_id, kind } => shared.enqueue(command.id, job_id, kind),
        Action::Browse { .. } | Action::Restore(_) => CommandResult::Failed {
            message: "Not supported yet.".into(),
        },
    };
    let control = Control::new(shutdown.clone());
    match api.command_result(command.id, &result, &control).await {
        Ok(()) | Err(ApiError::Halted(_)) => {}
        Err(ApiError::Removed) => {
            let _ = fatal.send(ApiError::Removed);
        }
        Err(error) => log(format!(
            "the result of command {} was not delivered: {error}",
            command.id
        )),
    }
}

async fn runner(
    api: Api,
    shared: std::sync::Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
) {
    let mut stopped = shutdown.clone();
    loop {
        if *shutdown.borrow() {
            return;
        }
        let Some((job, kind)) = shared.next() else {
            tokio::select! {
                () = shared.wake.notified() => {}
                _ = stopped.wait_for(|stop| *stop) => return,
            }
            continue;
        };
        log(format!("run of job {} starts", job.id));
        let control = Control::new(shutdown.clone());
        match backup::execute(&api, &job, kind, control).await {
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
            Err(error) => log(format!("run of job {} failed: {error}", job.id)),
        }
    }
}
