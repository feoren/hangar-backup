//! `run`: polls the server, answers its commands and works through the queue of restores and backup
//! runs, one after the other: a backup of files that are just being restored would be worth little.

mod lookups;
mod notes;
mod pausing;
mod poll;
mod queue;
mod restores;
mod runner;
mod state;
#[cfg(test)]
mod tests;
mod timetable;

use crate::access::{parent_weakness, Access, AccessError, Readers};
use crate::api::{Api, ApiError};
use crate::backup::Order;
use crate::connected::Connections;
use crate::disks::notes::Notes;
use crate::pause::Book;
use crate::place::holds_other_files;
use crate::schedule::Clock;
use crate::status::{write_server, Board, Server};
use crate::update::{self, Start};
use crate::upkeep::Upkeep;
use crate::{folders, log, running, trial, Settings};
use hangar_backup_protocol::agent::DeviceLimits;
use hangar_backup_protocol::VERSION;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::{mpsc, watch, Notify};

use self::notes::programs_ran;
use self::pausing::tell_pause;
use self::poll::poll_loop;
use self::queue::listen;
use self::runner::runner;
use self::state::{Shared, State, HOOK_GAP};
use self::timetable::keep_schedule;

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
    /// Ends the program with a failure, so the system starts the one now in its place.
    #[error("the agent was replaced and starts again")]
    Restart,
}

/// Told, not refused: installations that run must go on.
pub(crate) fn other_files(dir: &std::path::Path) -> String {
    format!(
        "\"{}\", the agent's folder, holds other files: choose an empty one. The agent keeps its \
         own files there, deletes \"trial\" and \"hive-\" folders and writes no restore into it",
        dir.display()
    )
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

/// Polls until `stop` is ready, then ends the running backup as failed and returns. Ends early
/// with an error when the server no longer knows the device.
pub async fn run(
    settings: &Settings,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), ServiceError> {
    // Before anything that could fail: a new program that does is counted and gives way.
    if let Ok(program) = std::env::current_exe() {
        if update::on_start(&settings.dir, &program, VERSION) == Start::Restart {
            return Err(ServiceError::Restart);
        }
    }
    // The file is looked at and read through one handle: a server named in a file that others could
    // change is not to be trusted with the data or the orders.
    let (access, readers) = Access::load_protected(&settings.dir)?;
    if readers == Readers::Others {
        log("the access file can be read by others than the system and the administrators".into());
    }
    if holds_other_files(&settings.dir) {
        log(other_files(&settings.dir));
    }
    // Told, not refused: a folder of one's own choice on a second drive is often such a one.
    if let Some(above) = parent_weakness(&settings.dir) {
        log(format!(
            "others can replace what is in \"{}\", above the agent's folder: choose a folder that \
             only the system and the administrators can change",
            above.display()
        ));
    }
    let _lock = lock_folder(&settings.dir)?;
    trial::sweep(&settings.dir);
    folders::sweep(&settings.dir);
    let timing = settings.timing;
    let origin = access.origin();
    let public = settings.status_dir != settings.dir;
    let api = Api::new(
        &access.address,
        access.fingerprint,
        Some(access.token),
        timing,
    )?;
    let upkeep = Upkeep::new(settings);
    api.announce(upkeep.features());
    let (stop_sender, shutdown) = watch::channel(false);
    let stop_sender = Arc::new(stop_sender);
    let forward = stop_sender.clone();
    let watcher = tokio::spawn(async move {
        stop.await;
        forward.send_replace(true);
    });
    let server = Server {
        address: access.address.clone(),
        device_id: access.device_id,
    };
    let interrupted = running::load(&settings.dir, &origin);
    // Stopped between the two notes: the one of the running backup counts.
    let begun = |order: &Order| {
        let same = |other: &Order| other.job_id == order.job_id && other.kind == order.kind;
        interrupted.as_ref().is_some_and(|(other, _)| same(other))
    };
    let later: Vec<Order> = running::load_later(&settings.dir, &origin)
        .into_iter()
        .filter(|order| !begun(order))
        .collect();
    let ran = programs_ran(&settings.dir);
    let shared = Arc::new(Shared {
        dir: settings.dir.clone(),
        interrupted: Mutex::new(interrupted),
        notes: Mutex::default(),
        origin: origin.clone(),
        connections: Mutex::new(Connections::load(&settings.dir, &origin)),
        asking: Mutex::new(None),
        listing: Default::default(),
        browsing: Default::default(),
        disk_listing: Default::default(),
        status_dir: settings.status_dir.clone(),
        state: Mutex::new(State {
            jobs: Vec::new(),
            clock: Clock::load(&settings.dir, &origin),
            board: Board::load(&settings.dir, &settings.status_dir, &origin, public)?,
            queue: VecDeque::new(),
            current: None,
            restores: VecDeque::new(),
            working: Vec::new(),
            // An order for a whole disk that has ended must not run again.
            undelivered: Notes::new(&settings.dir, &origin)
                .answers()
                .into_iter()
                .collect(),
            taken: VecDeque::new(),
            asked: HashMap::new(),
            ran: ran.clone(),
            limits: DeviceLimits::default(),
            held: None,
            after_pause: later
                .into_iter()
                .map(|order| {
                    let rested = ran.get(&order.job_id).map(|ran| *ran + HOOK_GAP);
                    (rested.unwrap_or_else(Instant::now), order)
                })
                .collect(),
            named: false,
        }),
        wake: Notify::new(),
        answered: watch::channel(()).0,
        restoring: Default::default(),
        upkeep,
        pause: Arc::new(Book::load(&settings.dir, &origin)),
        refetch: AtomicBool::new(false),
    });
    shared.show_pause(&mut shared.state());
    let telling = tokio::spawn(tell_pause(shared.clone(), api.clone(), shutdown.clone()));
    if let Err(error) = write_server(&settings.status_dir, public, &server) {
        log(format!("the icon cannot open the web interface: {error}"));
    }
    // Linux has no icon, so its service opens nothing to other users that nobody needs.
    let asking = (!(cfg!(target_os = "linux") && public)).then(|| {
        let dir = settings.status_dir.clone();
        tokio::spawn(listen(shared.clone(), dir, public, shutdown.clone()))
    });
    let (fatal_sender, mut fatal) = mpsc::unbounded_channel();
    let runner = tokio::spawn(runner(
        api.clone(),
        shared.clone(),
        shutdown.clone(),
        fatal_sender.clone(),
    ));
    let schedule = tokio::spawn(keep_schedule(
        shared.clone(),
        timing.schedule_interval,
        shutdown.clone(),
    ));
    let trial = update::on_trial(&settings.dir, VERSION).then(|| {
        let (shared, mut stopped) = (shared.clone(), shutdown.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = shared.upkeep.give_up_the_new_one(&shared.dir) => {}
                _ = stopped.wait_for(|stop| *stop) => {}
            }
        })
    });
    log(format!(
        "connected as device {} to {}",
        access.device_id, access.address
    ));

    let result = poll_loop(&api, &shared, &shutdown, &mut fatal, &fatal_sender).await;
    // Whatever ended the polling, the runner ends too; a run in progress is told to stop.
    stop_sender.send_replace(true);
    let _ = runner.await;
    let _ = schedule.await;
    let _ = telling.await;
    if let Some(asking) = asking {
        let _ = asking.await;
    }
    if let Some(trial) = trial {
        let _ = trial.await;
    }
    shared.state().board.leave();
    watcher.abort();
    match shared.upkeep.restarting() {
        true => Err(ServiceError::Restart),
        false => result.map_err(ServiceError::from),
    }
}
