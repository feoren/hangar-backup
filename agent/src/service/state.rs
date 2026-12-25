//! What the tasks of the service share, and what is kept in it.

use crate::backup::Order;
use crate::connected::Connections;
use crate::log;
use crate::pause::Book;
use crate::restore;
use crate::schedule::Clock;
use crate::status::{Board, Held};
use crate::trial::Trial;
use crate::upkeep::Upkeep;
use hangar_backup_protocol::agent::{CommandResult, DeviceLimits, ImageRestoreOrder, RestoreOrder};
use hangar_backup_protocol::ease::Drive;
use hangar_backup_protocol::Job;
use jiff::Timestamp;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};
use tokio::task::JoinHandle;

pub(super) struct State {
    pub(super) jobs: Vec<Job>,
    pub(super) clock: Clock,
    pub(super) board: Board,
    /// Each with the command that waits for it to begin.
    pub(super) queue: VecDeque<(Option<i64>, Order)>,
    /// The job whose backup left the queue last and is not over: it runs, or waits for the server.
    pub(super) current: Option<i64>,
    /// Before any backup: somebody waits for their files.
    pub(super) restores: VecDeque<(i64, Restoring)>,
    /// The backups that wait, the restores that wait or run, and the folders being listed. The
    /// server is told, so it does not hand them out again.
    pub(super) working: Vec<i64>,
    /// Results that could not be delivered. Their commands come again.
    pub(super) undelivered: HashMap<i64, CommandResult>,
    /// The last orders to back up: one handed out before the server heard that it has begun must not
    /// count twice.
    pub(super) taken: VecDeque<i64>,
    /// When somebody at this computer last started a backup of a job.
    pub(super) asked: HashMap<i64, Instant>,
    /// When the last run of a job ended.
    pub(super) ran: HashMap<i64, Instant>,
    /// How much the device holds back.
    pub(super) limits: DeviceLimits,
    /// What keeps the schedule waiting now.
    pub(super) held: Option<Held>,
    /// Backups that ended for a pause and are made after it, each not before its time.
    pub(super) after_pause: Vec<(Instant, Order)>,
    /// The server has named the jobs. Before that nothing says whether an order is still wanted.
    pub(super) named: bool,
}

impl State {
    /// Until when the programs of a job are not to run again for whoever is at the computer.
    pub(super) fn programs_rest(&self, job: &Job, now: Instant) -> Option<Instant> {
        let until = *self.ran.get(&job.id)? + HOOK_GAP;
        (has_programs(job) && now < until).then_some(until)
    }

    /// Whether a backup of the job waits for its turn or for the time after a pause.
    pub(super) fn waits(&self, job_id: i64) -> bool {
        let later = self.after_pause.iter().map(|(_, order)| order);
        let mut waiting = self.queue.iter().map(|(_, order)| order).chain(later);
        waiting.any(|order| order.job_id == job_id)
    }

    /// Whether somebody waits for files. A trial can wait for the end of a pause.
    pub(super) fn restore_waits(&self) -> bool {
        let mut waiting = self.restores.iter();
        waiting.any(|(_, order)| !matches!(order, Restoring::Trial(_)))
    }

    /// Tells the icon whose backup waits. After every change of the queue that it should see at once;
    /// the look at the schedule catches up on the others.
    pub(super) fn note_waiting(&mut self) {
        let later = self.after_pause.iter().map(|(_, order)| order.job_id);
        let queued = self
            .queue
            .iter()
            .map(|(_, order)| order.job_id)
            .chain(later);
        let waiting = queued
            .chain(self.current)
            .filter(|job| !self.board.is_running(*job))
            .collect();
        self.board.set_waiting(waiting);
    }

    /// Takes what only the schedule wants out of the queue while the schedule waits. It is due
    /// again, once, when the reason is gone.
    /// Returns the orders that were given up.
    pub(super) fn drop_held(&mut self) -> Vec<Order> {
        let mut dropped = Vec::new();
        if self.held.is_none() {
            return dropped;
        }
        let clock = &mut self.clock;
        self.queue.retain(|(_, order)| {
            if !order.hand {
                clock.drop(order.job_id);
                dropped.push(*order);
            }
            order.hand
        });
        dropped
    }
}

pub(super) fn has_programs(job: &Job) -> bool {
    let hooks = job.settings.hooks.as_ref();
    hooks.is_some_and(|hooks| hooks.before.is_some() || hooks.after.is_some())
}

/// Between the end of a run and the next one of a job with programs before or after it, when
/// somebody at the computer asks: the programs run with the rights of the agent.
pub(super) const HOOK_GAP: Duration = Duration::from_secs(15 * 60);

/// Runs of one order, when one after the other breaks off. Each one waits for the server for a
/// quarter of an hour and goes on where the last one was.
pub(super) const MAX_RUNS: u32 = 5;

/// What a restore writes: files, or the image of a source.
pub(super) enum Restoring {
    Files(RestoreOrder),
    Image(ImageRestoreOrder),
    /// A trial restore, which goes to a folder of the agent's own.
    Trial(Trial),
}

pub(super) enum Task {
    Backup(Option<i64>, Box<Job>, Order),
    Restore(i64, Restoring),
}

pub(super) struct Shared {
    pub(super) state: Mutex<State>,
    pub(super) wake: Notify,
    /// The agent's folder, where the hooks lie.
    pub(super) dir: PathBuf,
    /// The server, for the notes that are only good with it.
    pub(super) origin: String,
    /// The backup an earlier agent was in the middle of, until the server has named the jobs.
    pub(super) interrupted: Mutex<Option<(Order, Option<i64>)>>,
    /// One at a time writes down what is made later. Taken last, and nothing else under it.
    pub(super) notes: Mutex<()>,
    /// The jobs that wait for their drive.
    pub(super) connections: Mutex<Connections>,
    /// The question for the drives that is still open, as a dead drive keeps it.
    pub(super) asking: Mutex<Option<JoinHandle<Vec<Drive>>>>,
    /// Held by each thread that asks for the folders.
    pub(super) listing: Arc<()>,
    /// The same for browsing and for the list of disks.
    pub(super) browsing: Arc<()>,
    pub(super) disk_listing: Arc<()>,
    /// The same for measures and checks before deleting.
    pub(super) measuring: Arc<()>,
    /// Where the icon reads.
    pub(super) status_dir: PathBuf,
    /// Told after every poll the server answered.
    pub(super) answered: watch::Sender<()>,
    /// Held by the thread that writes a restore, also one that was left behind.
    pub(super) restoring: restore::Lane,
    /// Waking the computer and replacing the program.
    pub(super) upkeep: Upkeep,
    /// Whether the computer is paused.
    pub(super) pause: Arc<Book>,
    /// The config is to be asked for anew: the server has just heard of a pause made here.
    pub(super) refetch: AtomicBool,
}

impl Shared {
    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn set_jobs(&self, jobs: Vec<Job>) {
        let mut state = self.state();
        noted(state.clock.set_jobs(&jobs, Timestamp::now()));
        state.board.set_jobs(&jobs);
        state
            .asked
            .retain(|id, _| jobs.iter().any(|job| job.id == *id));
        state
            .ran
            .retain(|id, _| jobs.iter().any(|job| job.id == *id));
        state.jobs = jobs;
        state.named = true;
    }

    pub(super) fn set_limits(&self, limits: DeviceLimits) {
        self.state().limits = limits;
    }

    pub(super) fn connections(&self) -> MutexGuard<'_, Connections> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Without the note a missed time is not caught up after the next start; the backups go on.
pub(super) fn noted(saved: std::io::Result<()>) {
    if let Err(error) = saved {
        log(format!("the schedule cannot be noted: {error}"));
    }
}
