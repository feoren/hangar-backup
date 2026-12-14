//! `run`: polls the server, answers its commands and works through the queue of restores and backup
//! runs, one after the other: a backup of files that are just being restored would be worth little.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use hangar_backup_protocol::agent::{Action, Command, CommandResult, RestoreOrder};
use hangar_backup_protocol::{BackupKind, Job};
use tokio::sync::{mpsc, watch, Notify};

use crate::access::{Access, AccessError};
use crate::api::{Api, ApiError};
use crate::backup::{self, Order, RunError};
use crate::control::Control;
use crate::{log, restore, Settings};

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
    queue: VecDeque<Order>,
    /// Before any backup: somebody waits for their files.
    restores: VecDeque<(i64, RestoreOrder)>,
    /// The restores that wait or run. The server is told, so it does not hand them out again.
    working: Vec<i64>,
    /// Results that could not be delivered. Their commands come again.
    undelivered: HashMap<i64, CommandResult>,
    /// The last commands taken: one whose answer got lost comes again and must not count twice.
    taken: VecDeque<i64>,
}

const MAX_TAKEN: usize = 1000;
/// Runs of one order, when one after the other breaks off. Each one waits for the server for a
/// quarter of an hour and goes on where the last one was.
const MAX_RUNS: u32 = 5;

enum Task {
    Backup(Job, Order),
    Restore(i64, RestoreOrder),
}

struct Shared {
    state: Mutex<State>,
    wake: Notify,
    /// Told after every poll the server answered.
    answered: watch::Sender<()>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a job into the queue unless the same order waits there already. One that runs is taken
    /// all the same: the server only orders it when the run is over there, whatever this side
    /// thinks.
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
        let waits = |order: &Order| order.job_id == job_id && order.kind == kind;
        if !state.queue.iter().any(waits) {
            state.queue.push_back(Order {
                job_id,
                kind,
                after: None,
                broken: 0,
            });
            self.wake.notify_one();
        }
        CommandResult::Done
    }

    /// The result when there already is one that got lost on the way.
    fn enqueue_restore(&self, command: i64, order: RestoreOrder) -> Option<CommandResult> {
        let mut state = self.state();
        if let Some(result) = state.undelivered.get(&command) {
            return Some(result.clone());
        }
        // Handed out before the server heard that it is taken.
        if !state.working.contains(&command) {
            state.working.push(command);
            state.restores.push_back((command, order));
            self.wake.notify_one();
        }
        None
    }

    fn next(&self) -> Option<Task> {
        let mut state = self.state();
        if let Some((command, order)) = state.restores.pop_front() {
            return Some(Task::Restore(command, order));
        }
        while let Some(order) = state.queue.pop_front() {
            let job = state.jobs.iter().find(|job| job.id == order.job_id);
            if let Some(job) = job.cloned() {
                return Some(Task::Backup(job, order));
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
        answered: watch::channel(()).0,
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
        let working = shared.state().working.clone();
        let polled = tokio::select! {
            polled = api.poll(revision, &working) => polled,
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
                shared.answered.send_replace(());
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
        Action::RunJob { job_id, kind } => Some(shared.enqueue(command.id, job_id, kind)),
        Action::Restore(order) => shared.enqueue_restore(command.id, order),
        Action::Browse { .. } => Some(CommandResult::Failed {
            message: "Not supported yet.".into(),
        }),
    };
    if let Some(result) = result {
        if deliver(api, shutdown, fatal, command.id, &result).await {
            shared.state().undelivered.remove(&command.id);
        }
    }
}

/// `false` when the server did not get the result.
async fn deliver(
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

async fn run_restore(
    api: &Api,
    shared: &Shared,
    shutdown: &watch::Receiver<bool>,
    fatal: &mpsc::UnboundedSender<ApiError>,
    command: i64,
    order: RestoreOrder,
) {
    log(format!("restore {command} starts"));
    let control = Control::new(shutdown.clone());
    match restore::execute(api, command, order, control).await {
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
            if !deliver(api, shutdown, fatal, command, &result).await {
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
        let Some(task) = shared.next() else {
            tokio::select! {
                () = shared.wake.notified() => {}
                _ = stopped.wait_for(|stop| *stop) => return,
            }
            continue;
        };
        let (job, order) = match task {
            Task::Backup(job, order) => (job, order),
            Task::Restore(command, order) => {
                run_restore(&api, &shared, &shutdown, &fatal, command, order).await;
                continue;
            }
        };
        log(format!("run of job {} starts", job.id));
        let control = Control::new(shutdown.clone());
        match backup::execute(&api, &job, order, control).await {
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
            Err(RunError::BrokeOff { run_id, error }) if order.broken + 1 < MAX_RUNS => {
                log(format!(
                    "run of job {} broke off and starts again once the server answers: {error}",
                    job.id
                ));
                let mut answered = shared.answered.subscribe();
                tokio::select! {
                    _ = answered.changed() => {}
                    _ = stopped.wait_for(|stop| *stop) => return,
                }
                shared.state().queue.push_front(Order {
                    after: run_id,
                    broken: order.broken + 1,
                    ..order
                });
            }
            Err(error) => log(format!("run of job {} failed: {error}", job.id)),
        }
    }
}
