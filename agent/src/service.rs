//! `run`: polls the server, answers its commands and works through the queue of restores and backup
//! runs, one after the other: a backup of files that are just being restored would be worth little.

use crate::connected::Connections;
use crate::disks::notes::Notes;
use crate::running;
use crate::shared::Said;
use crate::update::{self, Start};
use crate::upkeep::Upkeep;
use crate::{drives, folders};
use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::ease::Drive;
use hangar_backup_protocol::reason;
use hangar_backup_protocol::RunStats;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, DeviceLimits, ImageRestoreOrder, Progress, RestoreOrder,
};
use hangar_backup_protocol::{BackupKind, Job, RunState, Trigger, VERSION};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, ZonedDateTime};
use tokio::sync::{mpsc, watch, Notify};
use tokio::task::JoinHandle;

use crate::access::{parent_weakness, Access, AccessError, Readers};
use crate::api::{Api, ApiError};
use crate::ask::{Asked, Channel, PauseFor, Wish};
use crate::backup::{self, Order, RunError};
use crate::control::Control;
use crate::pause::Book;
use crate::place::{holds_other_files, Private};
use crate::power::{self, Conditions};
use crate::schedule::{thoroughness, Clock};
use crate::status::{write_server, Board, Held, Outcome, Paused, Server};
use crate::system::{own_places, private_folders};
use crate::trial::Trial;
use crate::{browse, hooks, image_restore, log, restore, trial, Settings};
use hangar_backup_protocol::ease::{PauseRequest, PausedBy, MAX_PAUSE_MINUTES};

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

struct State {
    jobs: Vec<Job>,
    clock: Clock,
    board: Board,
    /// Each with the command that waits for it to begin.
    queue: VecDeque<(Option<i64>, Order)>,
    /// The job whose backup left the queue last and is not over: it runs, or waits for the server.
    current: Option<i64>,
    /// Before any backup: somebody waits for their files.
    restores: VecDeque<(i64, Restoring)>,
    /// The backups that wait, the restores that wait or run, and the folders being listed. The
    /// server is told, so it does not hand them out again.
    working: Vec<i64>,
    /// Results that could not be delivered. Their commands come again.
    undelivered: HashMap<i64, CommandResult>,
    /// The last orders to back up: one handed out before the server heard that it has begun must not
    /// count twice.
    taken: VecDeque<i64>,
    /// When somebody at this computer last started a backup of a job.
    asked: HashMap<i64, Instant>,
    /// When the last run of a job ended.
    ran: HashMap<i64, Instant>,
    /// How much the device holds back.
    limits: DeviceLimits,
    /// What keeps the schedule waiting now.
    held: Option<Held>,
    /// Backups that ended for a pause and are made after it, each not before its time.
    after_pause: Vec<(Instant, Order)>,
    /// The server has named the jobs. Before that nothing says whether an order is still wanted.
    named: bool,
}

impl State {
    /// Until when the programs of a job are not to run again for whoever is at the computer.
    fn programs_rest(&self, job: &Job, now: Instant) -> Option<Instant> {
        let until = *self.ran.get(&job.id)? + HOOK_GAP;
        (has_programs(job) && now < until).then_some(until)
    }

    /// Whether a backup of the job waits for its turn or for the time after a pause.
    fn waits(&self, job_id: i64) -> bool {
        let later = self.after_pause.iter().map(|(_, order)| order);
        let mut waiting = self.queue.iter().map(|(_, order)| order).chain(later);
        waiting.any(|order| order.job_id == job_id)
    }

    /// Whether somebody waits for files. A trial can wait for the end of a pause.
    fn restore_waits(&self) -> bool {
        let mut waiting = self.restores.iter();
        waiting.any(|(_, order)| !matches!(order, Restoring::Trial(_)))
    }

    /// Tells the icon whose backup waits. After every change of the queue that it should see at once;
    /// the look at the schedule catches up on the others.
    fn note_waiting(&mut self) {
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
    fn drop_held(&mut self) -> Vec<Order> {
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

fn has_programs(job: &Job) -> bool {
    let hooks = job.settings.hooks.as_ref();
    hooks.is_some_and(|hooks| hooks.before.is_some() || hooks.after.is_some())
}

/// When the programs of each job ran, as an earlier agent noted it: a restart, which any user may
/// cause, does not let them run sooner. A time that is still to come counts as now.
fn programs_ran(dir: &Path) -> HashMap<i64, Instant> {
    let (now, now_ms) = (Instant::now(), Timestamp::now().as_millisecond());
    let at = |(job, at_ms): (i64, i64)| {
        let ago = Duration::from_millis(u64::try_from(now_ms - at_ms).unwrap_or(0));
        (ago < HOOK_GAP).then(|| (job, now.checked_sub(ago).unwrap_or(now)))
    };
    running::programs_ran(dir)
        .into_iter()
        .filter_map(at)
        .collect()
}

const MAX_TAKEN: usize = 1000;
/// Between two backups of a job that somebody at the computer asks for: any program of any user may
/// ask, and each one makes a snapshot on the server.
const ASK_GAP: Duration = Duration::from_secs(60);
/// Between the end of a run and the next one of a job with programs before or after it, when
/// somebody at the computer asks: the programs run with the rights of the agent.
const HOOK_GAP: Duration = Duration::from_secs(15 * 60);
/// Between two tries to open the channel to the icon while somebody else holds its name.
const LISTEN_AGAIN: Duration = Duration::from_secs(30);
/// Runs of one order, when one after the other breaks off. Each one waits for the server for a
/// quarter of an hour and goes on where the last one was.
const MAX_RUNS: u32 = 5;
/// Questions for the folders that may be open at once, hanging ones counted.
const MAX_LISTING: usize = 2;
/// How long the schedule waits for the drives to answer.
const ASK_DRIVES: Duration = Duration::from_secs(1);
/// Between two tries of a program after a backup that is still owed.
const OWED_RETRY: Duration = Duration::from_secs(5 * 60);
/// After an hour of them, one a day: a program that is broken must not run for ever.
const OWED_TRIES: u32 = 12;
const OWED_LATER: Duration = Duration::from_secs(24 * 60 * 60);

/// What a restore writes: files, or the image of a source.
enum Restoring {
    Files(RestoreOrder),
    Image(ImageRestoreOrder),
    /// A trial restore, which goes to a folder of the agent's own.
    Trial(Trial),
}

enum Task {
    Backup(Option<i64>, Box<Job>, Order),
    Restore(i64, Restoring),
}

struct Shared {
    state: Mutex<State>,
    wake: Notify,
    /// The agent's folder, where the hooks lie.
    dir: PathBuf,
    /// The server, for the notes that are only good with it.
    origin: String,
    /// The backup an earlier agent was in the middle of, until the server has named the jobs.
    interrupted: Mutex<Option<(Order, Option<i64>)>>,
    /// One at a time writes down what is made later. Taken last, and nothing else under it.
    notes: Mutex<()>,
    /// The jobs that wait for their drive.
    connections: Mutex<Connections>,
    /// The question for the drives that is still open, as a dead drive keeps it.
    asking: Mutex<Option<JoinHandle<Vec<Drive>>>>,
    /// Held by each thread that asks for the folders.
    listing: Arc<()>,
    /// The same for browsing and for the list of disks.
    browsing: Arc<()>,
    disk_listing: Arc<()>,
    /// Where the icon reads.
    status_dir: PathBuf,
    /// Told after every poll the server answered.
    answered: watch::Sender<()>,
    /// Held by the thread that writes a restore, also one that was left behind.
    restoring: restore::Lane,
    /// Waking the computer and replacing the program.
    upkeep: Upkeep,
    /// Whether the computer is paused.
    pause: Arc<Book>,
    /// The config is to be asked for anew: the server has just heard of a pause made here.
    refetch: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a job into the queue. The command stays open until the backup begins, so the admin sees
    /// that it waits and can withdraw it. A job that runs is taken all the same: the server only
    /// orders it when the run is over there, whatever this side thinks.
    fn enqueue(&self, command: i64, job_id: i64, kind: BackupKind) -> Option<CommandResult> {
        let mut state = self.state();
        if state.taken.contains(&command) {
            // One that waits is answered when it begins.
            let begun = !state.working.contains(&command);
            return begun.then_some(CommandResult::Done);
        }
        if !state.jobs.iter().any(|job| job.id == job_id) {
            return Some(Said::new(reason::UNKNOWN_JOB, "Unknown job.").failed());
        }
        state.taken.push_back(command);
        if state.taken.len() > MAX_TAKEN {
            state.taken.pop_front();
        }
        // One that broke off and is about to go on, or one whose time has come.
        let waits = |(command, order): &&mut (Option<i64>, Order)| {
            command.is_none() && order.job_id == job_id && order.kind == kind
        };
        if let Some((_, order)) = state.queue.iter_mut().find(waits) {
            order.trigger = Trigger::Manual;
            order.hand = true;
            return Some(CommandResult::Done);
        }
        // One that waits since a pause need not wait any longer, and is not made twice.
        let since_pause =
            |(_, order): &(Instant, Order)| order.job_id == job_id && order.kind == kind;
        if let Some(at) = state.after_pause.iter().position(since_pause) {
            let (_, order) = state.after_pause.remove(at);
            let order = Order {
                trigger: Trigger::Manual,
                hand: true,
                ..order
            };
            self.note_later(&order);
            state.queue.push_back((None, order));
            self.wake.notify_one();
            return Some(CommandResult::Done);
        }
        state.working.push(command);
        let order = Order {
            job_id,
            kind,
            trigger: Trigger::Manual,
            until: None,
            after: None,
            broken: 0,
            hand: true,
        };
        state.queue.push_back((Some(command), order));
        self.wake.notify_one();
        None
    }

    /// Takes the wish of somebody at this computer for a backup of a job. Only one that is switched
    /// on: what the admin has stopped, nobody else starts.
    fn ask(&self, job_id: i64, now: Instant) -> Asked {
        let mut state = self.state();
        let known = state.jobs.iter().find(|job| job.id == job_id);
        let Some(job) = known.filter(|job| job.settings.enabled) else {
            return Asked::Unknown;
        };
        if self.pause.paused() {
            return Asked::Paused;
        }
        let method = job.settings.method.kind();
        let whole = job.settings.image.is_some();
        let resting = state.programs_rest(job, now).is_some();
        let waits = state.waits(job_id);
        if waits || state.current == Some(job_id) {
            return Asked::Busy;
        }
        if resting {
            return Asked::HooksSoon;
        }
        let last = state.asked.get(&job_id);
        if last.is_some_and(|last| now.duration_since(*last) < ASK_GAP) {
            return Asked::Soon;
        }
        state.asked.insert(job_id, now);
        let order = Order {
            job_id,
            // Without a backup to build upon the server makes it a full one.
            kind: if whole { BackupKind::Full } else { method },
            trigger: Trigger::Local,
            until: None,
            after: None,
            broken: 0,
            hand: true,
        };
        state.queue.push_back((None, order));
        state.note_waiting();
        self.wake.notify_one();
        Asked::Queued
    }

    fn set_jobs(&self, jobs: Vec<Job>) {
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

    /// The programs of the job are about to run, or just did. Noted before, too, so that a restart in
    /// between does not hide it.
    fn programs_run(&self, job: &Job) {
        self.ended(job.id, Instant::now());
        if !has_programs(job) {
            return;
        }
        let now_ms = Timestamp::now().as_millisecond();
        let keep_ms = HOOK_GAP.as_millis() as i64;
        if let Err(error) = running::note_programs(&self.dir, job.id, now_ms, keep_ms) {
            log(format!("the run of the programs cannot be noted: {error}"));
        }
    }

    /// A run of the job is over, however it ended.
    fn ended(&self, job_id: i64, now: Instant) {
        self.state().ran.insert(job_id, now);
    }

    /// Until the interrupted backup is in the queue nothing of the schedule joins it, which would
    /// make a second run of the same.
    fn goes_on_first(&self) -> bool {
        let interrupted = self.interrupted.lock();
        interrupted
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Notes the backup that runs, see [`running`]. Without the note it does not go on after a
    /// restart, and the schedule makes it up.
    fn note_running(&self, order: &Order, run_id: Option<i64>) {
        if let Err(error) = running::save(&self.dir, &self.origin, order, run_id) {
            log(format!("the running backup cannot be noted: {error}"));
            return;
        }
        // Only now: at every moment one of the two notes is there.
        self.note_not_later(order);
    }

    fn note_later(&self, order: &Order) {
        let _alone = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = running::put_off_until_later(&self.dir, &self.origin, order) {
            log(format!(
                "the backup after the pause cannot be noted: {error}"
            ));
        }
    }

    fn note_not_later(&self, order: &Order) {
        let _alone = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = running::no_longer_later(&self.dir, order) {
            log(format!("the note of a backup after a pause stays: {error}"));
        }
    }

    /// The backup an earlier agent was in the middle of goes on: its run is told as failed, and a
    /// new one goes on where it was. Not when the job is gone or was switched off, nor after
    /// [`MAX_RUNS`] runs; an admin who cancelled it is heard by the server, which starts none after.
    async fn resume(&self, api: &Api, shutdown: &watch::Receiver<bool>) {
        let interrupted = *self
            .interrupted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some((order, run_id)) = interrupted else {
            return;
        };
        let mut cancelled = false;
        if let Some(run_id) = run_id {
            // Cancelled while the agent was gone: the server says so to whoever reports.
            let progress = Progress {
                stats: RunStats::default(),
                current_path: None,
                held: false,
            };
            let control = Control::new(shutdown.clone());
            let answer = api.progress(run_id, &progress, &control).await;
            cancelled = answer.is_ok_and(|answer| answer.cancel);
            let (state, code, message) = match cancelled {
                true => (
                    RunState::Cancelled,
                    reason::CANCELLED,
                    "Cancelled by the admin.",
                ),
                false => (
                    RunState::Failed,
                    reason::AGENT_STOPPED,
                    "The agent was stopped.",
                ),
            };
            let finish = FinishRun {
                state,
                pages: 0,
                stats: RunStats::default(),
                warnings: Vec::new(),
                message: Some(message.to_owned()),
                reason: Some(Said::new(code, message).reason),
            };
            let control = Control::new(shutdown.clone());
            let limit = Some(api.timing().final_limit);
            // 409: it has been told or ended already.
            match api.finish(run_id, &finish, limit, &control).await {
                Err(error) if error.status() != Some(409) => {
                    log(format!("the end of run {run_id} was not told: {error}"));
                }
                _ => {}
            }
        }
        let mut state = self.state();
        // Under the lock of the state, so the schedule sees the order or waits for it.
        *self
            .interrupted
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let goes_on = !cancelled
            && order.broken + 1 < MAX_RUNS
            && state
                .jobs
                .iter()
                .any(|job| job.id == order.job_id && order.may_run(job));
        if !goes_on {
            // Given up: its time is over, or the schedule would order it again and again.
            if let Some(until) = order.until {
                noted(state.clock.done(order.job_id, until));
            }
            running::clear(&self.dir);
            return;
        }
        let again = Order {
            after: run_id.or(order.after),
            broken: order.broken + 1,
            // Claimed anew when it is taken, so the schedule knows that this is its backup.
            until: None,
            ..order
        };
        log(format!("run of job {} goes on", again.job_id));
        let job = state.jobs.iter().find(|job| job.id == again.job_id);
        if let Some(until) = job.and_then(|job| state.programs_rest(job, Instant::now())) {
            self.note_later(&again);
            running::clear(&self.dir);
            state.after_pause.push((until, again));
            return;
        }
        state.queue.push_front((None, again));
        self.wake.notify_one();
    }

    /// An order to update; kept in `working` while it waits.
    fn order_update(&self, command: i64, version: String) -> Option<CommandResult> {
        let result = self.upkeep.order(&self.dir, command, version);
        if result.is_none() {
            let mut state = self.state();
            if !state.working.contains(&command) {
                state.working.push(command);
            }
            drop(state);
            self.wake.notify_one();
        }
        result
    }

    /// Whether an update waits and may be made now. The caller has found no restore and no backup
    /// to run; a backup that broke off or a program that is owed still go first.
    fn update_due(&self) -> bool {
        self.upkeep.pending().is_some() && !self.goes_on_first() && !running::to_run(&self.dir)
    }

    /// Wakes the computer for the schedule, as far as the server asks for it.
    fn tend_wake(&self, on_battery: bool) {
        let owed = running::to_run(&self.dir);
        let pause = self.pause.until();
        let (limits, busy) = {
            let state = self.state();
            // What waits for the end of a pause keeps no computer awake.
            let waits = !state.queue.is_empty() || !state.after_pause.is_empty();
            let busy = owed
                || state.current.is_some()
                || (waits && pause.is_none())
                || !state.restores.is_empty()
                || self.upkeep.pending().is_some();
            (state.limits, busy)
        };
        self.upkeep.tend(pause, limits, on_battery, busy, |after| {
            self.state().clock.next(after, &TimeZone::system())
        });
    }

    fn set_limits(&self, limits: DeviceLimits) {
        self.state().limits = limits;
    }

    /// Notes what keeps the schedule waiting, and tells the icon when a backup waits for it.
    fn hold(&self, held: Option<Held>) {
        let mut state = self.state();
        if let Some(note) = held_note(state.held, held) {
            log(note.to_owned());
        }
        state.held = held;
        self.give_up(state.drop_held());
        self.show_pause(&mut state);
        let due = state.clock.has_due(Timestamp::now(), &TimeZone::system());
        state.board.set_held(held.filter(|_| due));
    }

    /// Jobs whose drive is to be heeded anew: their order was dropped before it began.
    fn give_up(&self, orders: Vec<Order>) {
        for order in orders {
            self.note_not_later(&order);
            noted(self.connections().given_up(order.job_id));
        }
    }

    fn connections(&self) -> MutexGuard<'_, Connections> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the jobs whose drive is there into the queue. Limits of the device put them off like
    /// a schedule.
    async fn enqueue_connected(&self) {
        let waiting: Vec<Job> = {
            let state = self.state();
            let waits = |job: &&Job| job.settings.enabled && job.settings.on_connect.is_some();
            state.jobs.iter().filter(waits).cloned().collect()
        };
        if waiting.is_empty() || self.goes_on_first() {
            return;
        }
        // Asking the drives may take a moment, and one that is dead never answers: the schedule
        // does not wait for it, and no second question joins the first.
        let open = self
            .asking
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut asked = open.unwrap_or_else(|| tokio::task::spawn_blocking(drives::list));
        match tokio::time::timeout(ASK_DRIVES, &mut asked).await {
            Ok(listed) => self.connect(&waiting, &listed.unwrap_or_default()),
            Err(_) => {
                *self.asking.lock().unwrap_or_else(PoisonError::into_inner) = Some(asked);
            }
        }
    }

    fn connect(&self, waiting: &[Job], drives: &[Drive]) {
        let now_ms = Timestamp::now().as_millisecond();
        let mut state = self.state();
        let mut connections = self.connections();
        for job in waiting {
            let Some(wanted) = &job.settings.on_connect else {
                continue;
            };
            let drive = drives
                .iter()
                .find(|drive| drive.volume.as_ref() == Some(&wanted.volume));
            if let Some(drive) = drive {
                noted(connections.seen(job, drive));
            }
            let there = drive.is_some();
            let due = connections.due(job.id, wanted, there, now_ms);
            let busy = state.current == Some(job.id) || state.waits(job.id);
            // As for a wish: taking the drive out and putting it back is one, too.
            let resting = state.programs_rest(job, Instant::now()).is_some();
            if !due || busy || resting || state.held.is_some() || self.pause.paused() {
                continue;
            }
            noted(connections.begun(job.id, now_ms));
            let order = Order {
                job_id: job.id,
                kind: job.settings.method.kind(),
                trigger: Trigger::Connected,
                until: None,
                after: None,
                broken: 0,
                hand: false,
            };
            // The drive counts as heeded from now on, so a restart must not forget the order.
            self.note_later(&order);
            state.queue.push_back((None, order));
            self.wake.notify_one();
        }
    }

    /// Takes the backups whose time has come into the queue.
    fn enqueue_due(&self) {
        let mut state = self.state();
        // Until the server has named the jobs nothing can begin. They are late meanwhile.
        // While the schedule waits, the times stay open and count as one later.
        let waits = state.held.is_some() || self.pause.paused();
        if state.jobs.is_empty() || waits || self.goes_on_first() {
            return;
        }
        for due in state.clock.due(Timestamp::now(), &TimeZone::system()) {
            // One that waits and reads as much does for both.
            let does = |order: &&mut Order| {
                order.job_id == due.job_id && thoroughness(order.kind) >= thoroughness(due.kind)
            };
            let state = &mut *state;
            let later = state.after_pause.iter_mut().map(|(_, order)| order);
            let mut waiting = state.queue.iter_mut().map(|(_, order)| order).chain(later);
            if let Some(order) = waiting.find(does) {
                order.until = Some(due.until);
                // Its snapshot is one of the schedule now and counts like the others.
                if order.trigger == Trigger::Local {
                    order.trigger = Trigger::Schedule;
                }
                continue;
            }
            let order = Order {
                job_id: due.job_id,
                kind: due.kind,
                trigger: Trigger::Schedule,
                until: Some(due.until),
                after: None,
                broken: 0,
                hand: false,
            };
            state.queue.push_back((None, order));
            self.wake.notify_one();
        }
    }

    /// After the last try of an order. With `again` its time is due once more: the agent was stopped
    /// in the middle, or the admin took back the order that stood for it.
    fn settle(&self, order: Order, again: bool) {
        let mut state = self.state();
        match order.until {
            Some(_) if again => state.clock.drop(order.job_id),
            Some(until) => noted(state.clock.done(order.job_id, until)),
            None => {}
        }
    }

    /// The result when there already is one that got lost on the way.
    fn enqueue_restore(&self, command: i64, order: Restoring) -> Option<CommandResult> {
        let mut state = self.state();
        if let Some(result) = state.undelivered.get(&command) {
            return Some(result.clone());
        }
        // Handed out before the server heard that it is taken.
        if !state.working.contains(&command) {
            state.working.push(command);
            state.restores.push_back((command, order));
            self.pause.set_restore_waits(state.restore_waits());
            self.wake.notify_one();
        }
        None
    }

    /// Until the server has answered a poll; `false` when the agent stops first.
    async fn wait_for_server(&self, shutdown: &watch::Receiver<bool>) -> bool {
        let (mut answered, mut stopped) = (self.answered.subscribe(), shutdown.clone());
        tokio::select! {
            _ = answered.changed() => true,
            _ = stopped.wait_for(|stop| *stop) => false,
        }
    }

    fn next(&self) -> Option<Task> {
        let mut state = self.state();
        state.current = None;
        let paused = self.pause.paused();
        // First what was interrupted: only one backup has its note, see [`running`].
        let ready = !paused && !self.goes_on_first();
        if ready && state.named {
            self.requeue_paused(&mut state);
        }
        // Also a run of the schedule that broke off or was paused and was to go on.
        let dropped = state.drop_held();
        self.give_up(dropped);
        let task = self.take(&mut state, paused, ready);
        self.pause.set_restore_waits(state.restore_waits());
        if let Some(Task::Backup(_, job, _)) = &task {
            state.current = Some(job.id);
        }
        state.note_waiting();
        task
    }

    fn take(&self, state: &mut State, paused: bool, ready: bool) -> Option<Task> {
        // A restore never waits for the end of a pause, also not behind a trial, which does.
        let may_run =
            |(_, order): &(i64, Restoring)| !paused || !matches!(order, Restoring::Trial(_));
        let restore = state.restores.iter().position(may_run);
        if let Some((command, order)) = restore.and_then(|at| state.restores.remove(at)) {
            return Some(Task::Restore(command, order));
        }
        if !ready {
            return None;
        }
        while let Some((command, mut order)) = state.queue.pop_front() {
            // Disabled meanwhile: that stops the schedule and whoever sits at the device, not what
            // the admin orders.
            let wanted = |job: &&Job| job.id == order.job_id && order.may_run(job);
            let job = state.jobs.iter().find(wanted);
            if let Some(job) = job.cloned() {
                // Ordered by hand, perhaps while the schedule waits or before it was looked at.
                if order.until.is_none() {
                    let (now, zone) = (Timestamp::now(), TimeZone::system());
                    order.until = state.clock.claim(job.id, order.kind, now, &zone);
                    // Its snapshot is one of the schedule then and counts like the others.
                    if order.until.is_some() && order.trigger == Trigger::Local {
                        order.trigger = Trigger::Schedule;
                    }
                }
                return Some(Task::Backup(command, Box::new(job), order));
            }
            state.clock.drop(order.job_id);
            self.note_not_later(&order);
            // Comes again and is answered then.
            state.working.retain(|id| Some(*id) != command);
            state.taken.retain(|id| Some(*id) != command);
        }
        None
    }
}

impl Shared {
    /// What the icon is told about the pause.
    fn show_pause(&self, state: &mut State) {
        let until = self.pause.until();
        let shown = until.map(|until| Paused {
            until: until.map(|ms| ms / 1000),
        });
        state.board.set_pause(self.pause.takes(), shown);
    }

    /// Somebody at this computer pauses the backups, or goes on with `None`.
    fn ask_pause(&self, pause: Option<PauseFor>) -> Asked {
        let request = pause.map(|pause| PauseRequest {
            minutes: match pause {
                PauseFor::Hour => Some(60),
                PauseFor::Morning => {
                    Some(minutes_to_morning(Timestamp::now(), &TimeZone::system()))
                }
                PauseFor::Open => None,
            },
        });
        let mut state = self.state();
        if !self.pause.set_here(request) {
            return Asked::Unknown;
        }
        log(match request {
            Some(_) => "backups paused at this computer".to_owned(),
            None => "backups go on: asked for at this computer".to_owned(),
        });
        self.show_pause(&mut state);
        self.wake.notify_one();
        Asked::Done
    }

    /// Keeps a backup that ended for a pause, to be made after it. A job with programs waits as
    /// long as one that is asked for here when somebody here made the pause, also when it is over
    /// by now: whoever sits at the computer must not run the administrator's programs as often as
    /// they like.
    fn after_pause(&self, job: &Job, order: Order, by: PausedBy, not_before: Instant) {
        let not_before = match has_programs(job) && by == PausedBy::Device {
            true => not_before.max(Instant::now() + HOOK_GAP),
            false => not_before,
        };
        // No run goes on after a restart: the server has heard how it ended.
        self.note_later(&order);
        running::clear(&self.dir);
        log(format!(
            "run of job {} is made after the pause",
            order.job_id
        ));
        self.state().after_pause.push((not_before, order));
    }

    fn requeue_paused(&self, state: &mut State) {
        let now = Instant::now();
        let ready = state.after_pause.extract_if(.., |(at, _)| *at <= now);
        let ready: Vec<Order> = ready.map(|(_, order)| order).collect();
        // Behind a run that broke off: only that one has its note, see [`running`].
        let broken = |(_, order): &&(Option<i64>, Order)| order.broken > 0;
        let at = state.queue.iter().take_while(broken).count();
        for order in ready.into_iter().rev() {
            state.queue.insert(at, (None, order));
        }
    }
}

/// Until it is six o'clock in the morning the next time.
fn minutes_to_morning(now: Timestamp, zone: &TimeZone) -> u32 {
    let local = ZonedDateTime::new(now, zone.clone());
    let days = i64::from(local.hour() >= 6);
    let morning = local
        .date()
        .checked_add(days.days())
        .ok()
        .and_then(|date| date.at(6, 0, 0, 0).to_zoned_datetime(zone.clone()).ok());
    let minutes = morning.map_or(12 * 60, |morning| {
        (morning.timestamp().as_second() - now.as_second()) / 60
    });
    u32::try_from(minutes)
        .unwrap_or(1)
        .clamp(1, MAX_PAUSE_MINUTES)
}

/// Tells the server of a pause made here, as soon as it can be reached.
async fn tell_pause(shared: Arc<Shared>, api: Api, shutdown: watch::Receiver<bool>) {
    let mut stopped = shutdown.clone();
    let mut answered = shared.answered.subscribe();
    loop {
        if let Some((at, change)) = shared.pause.unsent() {
            let control = Control::new(shutdown.clone());
            match api.pause(&change, &control).await {
                Ok(()) => {
                    // Before it counts as told: the next config is the server's last word.
                    shared.refetch.store(true, Ordering::Relaxed);
                    shared.pause.sent(at);
                    continue;
                }
                Err(error) if refused(&error) => {
                    log(format!("the server did not take the pause: {error}"));
                    shared.refetch.store(true, Ordering::Relaxed);
                    shared.pause.sent(at);
                    continue;
                }
                Err(ApiError::Halted(_)) => return,
                // Tried again with the next answer of the server.
                Err(_) => {}
            }
        }
        tokio::select! {
            () = shared.pause.changed.notified() => {}
            _ = answered.changed() => {}
            _ = stopped.wait_for(|stop| *stop) => return,
        }
    }
}

/// The server has seen it and says no: sending it again would change nothing.
fn refused(error: &ApiError) -> bool {
    !error.is_break() && matches!(error.status(), Some(400..=499))
}

/// The line of the log when what keeps the schedule waiting changes. No job is named.
fn held_note(before: Option<Held>, now: Option<Held>) -> Option<&'static str> {
    if before == now {
        return None;
    }
    Some(match now {
        Some(Held::Battery) => "scheduled backups wait: the computer runs on battery",
        Some(Held::Metered) => "scheduled backups wait: the connection is metered",
        None => "scheduled backups no longer wait",
    })
}

/// Without the note a missed time is not caught up after the next start; the backups go on.
fn noted(saved: std::io::Result<()>) {
    if let Err(error) = saved {
        log(format!("the schedule cannot be noted: {error}"));
    }
}

/// Takes the wishes from the icon until the agent stops. The backups go on without it; the icon then
/// offers no start.
async fn listen(shared: Arc<Shared>, dir: PathBuf, public: bool, shutdown: watch::Receiver<bool>) {
    let mut stopped = shutdown.clone();
    let mut told = false;
    loop {
        match Channel::open(&dir, public) {
            Ok(channel) => {
                shared.state().board.set_can_start();
                let answer = |wish| match wish {
                    Wish::Backup(job) => shared.ask(job, Instant::now()),
                    Wish::Pause(pause) => shared.ask_pause(pause),
                };
                return channel.serve(shutdown, answer).await;
            }
            Err(error) if !told => {
                log(format!("the icon cannot start backups: {error}"));
                told = true;
            }
            Err(_) => {}
        }
        let wait = tokio::time::timeout(LISTEN_AGAIN, stopped.wait_for(|stop| *stop));
        if wait.await.is_ok() {
            return;
        }
    }
}

async fn conditions(limits: DeviceLimits) -> Conditions {
    match limits.wait_on_battery || limits.wait_on_metered {
        // Asking the system may take a moment.
        true => tokio::task::spawn_blocking(power::conditions)
            .await
            .unwrap_or_default(),
        false => Conditions::default(),
    }
}

/// Looks at the schedule until the agent stops.
async fn keep_schedule(shared: Arc<Shared>, interval: Duration, shutdown: watch::Receiver<bool>) {
    let mut stopped = shutdown.clone();
    while tokio::time::timeout(interval, stopped.wait_for(|stop| *stop))
        .await
        .is_err()
    {
        let limits = shared.state().limits;
        let now = conditions(limits).await;
        shared.hold(power::holds(limits, now));
        shared.enqueue_due();
        shared.enqueue_connected().await;
        if shared.upkeep.can_wake() {
            let tending = shared.clone();
            let on_battery = now.on_battery;
            let _ = tokio::task::spawn_blocking(move || tending.tend_wake(on_battery)).await;
        }
        let mut state = shared.state();
        state.note_waiting();
        // A pause that is over, or an order that has waited long enough.
        if !state.queue.is_empty() || !state.after_pause.is_empty() {
            shared.wake.notify_one();
        }
        let late = state.clock.late(Timestamp::now(), &TimeZone::system());
        state.board.refresh(late);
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

async fn poll_loop(
    api: &Api,
    shared: &Arc<Shared>,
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

/// Runs `work`, which asks the system about drives, off the runtime. `None` when it does not end
/// within `limit`, or when too many of its `lane` still wait: behind a dead drive a thread stays
/// for good, so many are left there, and no more.
async fn bounded<T: Send + 'static>(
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

async fn list_disks(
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

async fn list_folders(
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

async fn browse(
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

fn forget_disk_order(shared: &Shared, command: i64) {
    if let Err(error) = Notes::new(&shared.dir, &shared.origin).forget(command) {
        log(format!("the note of command {command} stays: {error}"));
    }
}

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

async fn runner(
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

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::{Hooks, JobSettings, Retention, Schedule};

    use super::*;
    use crate::testutil::TempDir;

    fn job(enabled: bool) -> Job {
        Job {
            id: 1,
            device_id: 1,
            settings: JobSettings {
                name: "Test".into(),
                enabled,
                method: Default::default(),
                paths: vec!["/a".into()],
                excludes: Vec::new(),
                schedules: vec![Schedule {
                    kind: BackupKind::Full,
                    weekdays: (0..7).collect(),
                    minute: 0,
                }],
                retention: Retention::default(),
                image: None,
                hooks: None,
                on_connect: None,
            },
        }
    }

    /// A drive that does not answer must not pile up threads, however often the server asks.
    #[tokio::test(flavor = "multi_thread")]
    async fn questions_that_hang_are_given_up_and_no_more_are_started() {
        let lane = Arc::new(());
        let started = Arc::new(AtomicBool::new(false));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = Arc::new(Mutex::new(held));
        for _ in 0..MAX_LISTING {
            let held = held.clone();
            let told = bounded(&lane, Duration::from_millis(50), move || {
                let _ = held.lock().unwrap().recv();
            });
            assert!(told.await.is_none());
        }
        let noted = started.clone();
        let told = bounded(&lane, Duration::from_secs(5), move || {
            noted.store(true, Ordering::SeqCst);
        });
        assert!(told.await.is_none());
        assert!(!started.load(Ordering::SeqCst));
        drop(release);
    }

    /// An agent whose one job has missed a time.
    fn late(dir: &TempDir) -> Shared {
        let long_ago = Timestamp::UNIX_EPOCH;
        let mut clock = Clock::load(dir.path(), "here");
        clock.set_jobs(&[job(true)], long_ago).unwrap();
        let shared = Shared {
            dir: dir.path().to_owned(),
            origin: "here".into(),
            interrupted: Mutex::new(None),
            notes: Mutex::default(),
            connections: Mutex::new(Connections::load(dir.path(), "here")),
            asking: Mutex::new(None),
            listing: Default::default(),
            browsing: Default::default(),
            disk_listing: Default::default(),
            status_dir: dir.path().to_owned(),
            state: Mutex::new(State {
                jobs: Vec::new(),
                clock,
                board: Board::load(dir.path(), dir.path(), "here", false).unwrap(),
                queue: VecDeque::new(),
                current: None,
                restores: VecDeque::new(),
                working: Vec::new(),
                undelivered: HashMap::new(),
                taken: VecDeque::new(),
                asked: HashMap::new(),
                ran: HashMap::new(),
                limits: DeviceLimits::default(),
                held: None,
                after_pause: Vec::new(),
                named: false,
            }),
            wake: Notify::new(),
            answered: watch::channel(()).0,
            restoring: Default::default(),
            upkeep: Upkeep::default(),
            pause: Arc::new(Book::load(dir.path(), "here")),
            refetch: AtomicBool::new(false),
        };
        shared.set_jobs(vec![job(true)]);
        shared
    }

    fn api() -> Api {
        let timing = crate::timing::Timing::default();
        Api::new("http://127.0.0.1:1", None, None, timing).unwrap()
    }

    fn interrupted(shared: &Shared, broken: u32, until: Option<Timestamp>) {
        let order = Order {
            job_id: 1,
            kind: BackupKind::Full,
            trigger: Trigger::Schedule,
            until,
            after: None,
            broken,
            hand: false,
        };
        *shared.interrupted.lock().unwrap() = Some((order, None));
    }

    /// A backup that takes the agent down every time must not be ordered for ever.
    #[tokio::test]
    async fn a_time_that_is_given_up_is_done() {
        let dir = TempDir::new("service-given-up");
        let shared = late(&dir);
        interrupted(&shared, MAX_RUNS - 1, Some(Timestamp::now()));
        shared.resume(&api(), &watch::channel(false).1).await;
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 0);
    }

    #[tokio::test]
    async fn an_interrupted_backup_comes_before_the_schedule_and_not_for_a_job_switched_off() {
        let dir = TempDir::new("service-interrupted");
        let shared = late(&dir);
        interrupted(&shared, 0, None);
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 0, "the interrupted one first");
        shared.set_jobs(vec![job(false)]);
        shared.resume(&api(), &watch::channel(false).1).await;
        assert_eq!(shared.state().queue.len(), 0);
    }

    fn waiting_for(shared: &Shared) -> (Job, Drive) {
        let mut waits = job(true);
        waits.settings.on_connect = Some(hangar_backup_protocol::OnConnect {
            volume: "stick".into(),
            every_hours: 24,
        });
        shared.set_jobs(vec![waits.clone()]);
        let drive = Drive {
            path: "/stick".into(),
            label: None,
            volume: Some("stick".into()),
            removable: true,
            system: false,
            size: 0,
            free: 0,
        };
        (waits, drive)
    }

    #[test]
    fn limits_hold_back_a_drive_and_one_given_up_is_taken_again() {
        let dir = TempDir::new("service-connect");
        let shared = late(&dir);
        let (waits, drive) = waiting_for(&shared);
        let (waits, drives) = ([waits], [drive]);
        shared.state().held = Some(Held::Battery);
        shared.connect(&waits, &drives);
        assert_eq!(shared.state().queue.len(), 0, "the device's limits");
        shared.state().held = None;
        shared.connect(&waits, &drives);
        assert_eq!(shared.state().queue.len(), 1);
        // Held before it began: the order is dropped on the way to the runner.
        shared.state().held = Some(Held::Battery);
        assert!(shared.next().is_none());
        shared.state().held = None;
        shared.connect(&waits, &drives);
        assert_eq!(shared.state().queue.len(), 1);
    }

    #[tokio::test]
    async fn a_drive_that_never_answers_holds_up_no_schedule() {
        let hooks = crate::testing::Hooks::take();
        hooks.slow_listing(Duration::from_secs(3));
        let dir = TempDir::new("service-dead-drive");
        let shared = late(&dir);
        let mut waits = job(true);
        waits.settings.on_connect = Some(hangar_backup_protocol::OnConnect {
            volume: "none".into(),
            every_hours: 1,
        });
        shared.set_jobs(vec![waits]);
        for _ in 0..3 {
            let asked = tokio::time::timeout(Duration::from_secs(2), shared.enqueue_connected());
            asked.await.expect("the drives held up the schedule");
        }
        assert_eq!(
            hooks.drives_asked(),
            1,
            "no second question while one is open"
        );
    }

    #[test]
    fn one_backup_does_for_an_order_and_a_missed_time() {
        let dir = TempDir::new("service-order-first");
        let shared = late(&dir);
        assert_eq!(shared.enqueue(7, 1, BackupKind::Full), None);
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 1);
        let Some(Task::Backup(Some(7), _, order)) = shared.next() else {
            panic!("the order waits");
        };
        // Withdrawn: the missed time still wants its backup.
        shared.settle(order, true);
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 1);
    }

    #[test]
    fn less_than_the_schedule_wants_does_not_do_for_it() {
        let dir = TempDir::new("service-less");
        let shared = late(&dir);
        shared.enqueue(7, 1, BackupKind::Incremental);
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 2);
    }

    #[test]
    fn somebody_at_the_computer_starts_a_job_once_a_minute_and_never_one_switched_off() {
        let dir = TempDir::new("service-ask");
        let shared = late(&dir);
        let now = Instant::now();
        assert_eq!(shared.ask(2, now), Asked::Unknown);
        assert_eq!(shared.ask(1, now), Asked::Queued);
        assert_eq!(shared.ask(1, now), Asked::Busy, "it waits");
        let Some(Task::Backup(None, begun, order)) = shared.next() else {
            panic!("the backup waits");
        };
        // No backup of the schedule. The server makes it whole when it is the first one.
        shared.state().note_waiting();
        assert_eq!(
            shared.ask(1, now + ASK_GAP),
            Asked::Busy,
            "the server is awaited"
        );
        assert_eq!(
            (order.kind, order.trigger, order.until),
            (BackupKind::Incremental, Trigger::Local, None)
        );
        shared.state().board.begin(&begun);
        assert_eq!(shared.ask(1, now + ASK_GAP), Asked::Busy, "it runs");
        let outcome = Outcome {
            state: RunState::Succeeded,
            kind: BackupKind::Full,
            stats: Default::default(),
        };
        shared.state().board.end(&begun, Some(outcome));
        assert!(shared.next().is_none());
        assert_eq!(shared.ask(1, now + ASK_GAP / 2), Asked::Soon);
        assert_eq!(shared.ask(1, now + ASK_GAP), Asked::Queued);
        // It waits while the admin switches the job off.
        shared.set_jobs(vec![job(false)]);
        assert!(shared.next().is_none());
        assert_eq!(shared.ask(1, now + ASK_GAP * 9), Asked::Unknown);
    }

    /// Whoever sits at the computer must not be able to run the administrator's programs as often
    /// as they like.
    #[test]
    fn a_job_with_programs_is_started_here_a_quarter_hour_after_its_last_run_at_the_soonest() {
        let dir = TempDir::new("service-ask-hooks");
        let shared = late(&dir);
        let mut hooked = job(true);
        hooked.settings.hooks = Some(Hooks {
            before: None,
            after: Some("after.ps1".into()),
        });
        shared.set_jobs(vec![hooked]);
        let now = Instant::now();
        assert_eq!(shared.ask(1, now), Asked::Queued, "never run before");
        assert!(shared.next().is_some());
        let ran = now + HOOK_GAP * 3;
        shared.ended(1, ran);
        assert!(shared.next().is_none());
        for soon in [ran, ran + ASK_GAP, ran + HOOK_GAP - Duration::from_secs(1)] {
            assert_eq!(shared.ask(1, soon), Asked::HooksSoon);
        }
        assert_eq!(shared.ask(1, ran + HOOK_GAP), Asked::Queued);
        // Without programs the minute between two wishes is all.
        assert!(shared.next().is_some());
        assert!(shared.next().is_none());
        shared.set_jobs(vec![job(true)]);
        shared.ended(1, ran + HOOK_GAP);
        assert_eq!(shared.ask(1, ran + HOOK_GAP + ASK_GAP), Asked::Queued);
    }

    fn paused(shared: &Shared, paused: bool) {
        shared.pause.apply(true, None, None);
        shared
            .pause
            .set_here(paused.then_some(PauseRequest { minutes: None }));
    }

    #[test]
    fn a_pause_holds_back_the_schedule_which_is_made_up_once() {
        let dir = TempDir::new("service-pause");
        let shared = late(&dir);
        paused(&shared, true);
        shared.enqueue_due();
        assert!(shared.state().queue.is_empty());
        assert_eq!(shared.ask(1, Instant::now()), Asked::Paused);
        // One that was in the queue when the pause began waits there.
        assert_eq!(shared.enqueue(7, 1, BackupKind::Full), None);
        assert!(shared.next().is_none());
        assert_eq!(shared.state().queue.len(), 1);
        paused(&shared, false);
        shared.enqueue_due();
        let Some(Task::Backup(Some(7), _, order)) = shared.next() else {
            panic!("the order waits");
        };
        shared.settle(order, false);
        shared.enqueue_due();
        assert!(shared.next().is_none(), "once");
    }

    #[test]
    fn a_pause_holds_back_a_drive() {
        let dir = TempDir::new("service-pause-drive");
        let shared = late(&dir);
        let (waits, drive) = waiting_for(&shared);
        let (waits, drives) = ([waits], [drive]);
        paused(&shared, true);
        shared.connect(&waits, &drives);
        assert!(shared.state().queue.is_empty());
        paused(&shared, false);
        shared.connect(&waits, &drives);
        assert_eq!(shared.state().queue.len(), 1);
    }

    /// Whoever sits at the computer must not run the programs of a job by pausing and going on.
    #[test]
    fn a_job_with_programs_paused_here_is_made_a_quarter_hour_later() {
        let dir = TempDir::new("service-pause-hooks");
        let shared = late(&dir);
        let mut hooked = job(true);
        hooked.settings.hooks = Some(Hooks {
            before: Some("before.ps1".into()),
            after: None,
        });
        shared.set_jobs(vec![hooked.clone()]);
        assert_eq!(shared.ask(1, Instant::now()), Asked::Queued);
        let Some(Task::Backup(None, _, order)) = shared.next() else {
            panic!("the backup waits");
        };
        // Going on before the run is over changes nothing.
        paused(&shared, true);
        paused(&shared, false);
        shared.after_pause(&hooked, order, PausedBy::Device, Instant::now());
        assert!(shared.next().is_none(), "not yet");
        assert_eq!(shared.state().after_pause.len(), 1);
        assert_eq!(shared.ask(1, Instant::now()), Asked::Busy);
        // The schedule makes no second one of it, and the admin need not wait.
        shared.state().after_pause[0].1.kind = BackupKind::Full;
        let order = Order {
            kind: BackupKind::Full,
            ..order
        };
        shared.enqueue_due();
        assert!(shared.state().queue.is_empty());
        let done = shared.enqueue(7, 1, order.kind);
        assert_eq!(done, Some(CommandResult::Done));
        assert!(matches!(shared.next(), Some(Task::Backup(None, ..))));
        assert!(shared.next().is_none(), "once");
    }

    /// What whoever sits at the computer can bring about: a restart, a drive taken out and put back.
    #[tokio::test]
    async fn neither_a_restart_nor_a_drive_runs_the_programs_sooner() {
        let dir = TempDir::new("service-programs-rest");
        let shared = late(&dir);
        let (mut hooked, drive) = waiting_for(&shared);
        hooked.settings.hooks = Some(Hooks {
            before: None,
            after: Some("after.ps1".into()),
        });
        shared.programs_run(&hooked);
        shared.connect(std::slice::from_ref(&hooked), &[drive]);
        assert!(shared.state().queue.is_empty(), "the drive");

        let anew = late(&dir);
        anew.state().ran = programs_ran(&anew.dir);
        anew.set_jobs(vec![hooked.clone()]);
        assert_eq!(anew.ask(hooked.id, Instant::now()), Asked::HooksSoon);
        let order = Order {
            job_id: hooked.id,
            kind: BackupKind::Full,
            trigger: Trigger::Connected,
            until: None,
            after: None,
            broken: 0,
            hand: false,
        };
        *anew.interrupted.lock().unwrap() = Some((order, None));
        let (_stop, shutdown) = watch::channel(false);
        anew.resume(&api(), &shutdown).await;
        assert!(anew.next().is_none(), "what was interrupted");
        assert_eq!(running::load_later(&anew.dir, "here").len(), 1);

        // Long ago, and by a clock that was ahead.
        let now_ms = Timestamp::now().as_millisecond();
        let gap_ms = HOOK_GAP.as_millis() as i64;
        running::note_programs(&anew.dir, 1, now_ms - gap_ms, i64::MAX).unwrap();
        running::note_programs(&anew.dir, 2, now_ms + 9 * gap_ms, i64::MAX).unwrap();
        let ran = programs_ran(&anew.dir);
        assert!(!ran.contains_key(&1) && ran[&2] <= Instant::now());
    }

    /// The runner looks for work before the server has answered the first time.
    #[test]
    fn a_backup_for_after_the_pause_waits_for_the_names_of_the_jobs() {
        let dir = TempDir::new("service-pause-named");
        let shared = late(&dir);
        let order = |hand| Order {
            job_id: 1,
            kind: BackupKind::Full,
            trigger: match hand {
                true => Trigger::Manual,
                false => Trigger::Schedule,
            },
            until: None,
            after: None,
            broken: 0,
            hand,
        };
        shared.note_later(&order(true));
        {
            let mut state = shared.state();
            state.after_pause = vec![(Instant::now(), order(true))];
            (state.jobs, state.named) = (Vec::new(), false);
        }
        assert!(shared.next().is_none());
        assert_eq!(running::load_later(&shared.dir, "here").len(), 1);
        shared.set_jobs(vec![job(true)]);
        assert!(shared.next().is_some());

        // One of the schedule heeds the limits of the device, and leaves no note.
        shared.note_later(&order(false));
        let mut state = shared.state();
        state.after_pause = vec![(Instant::now(), order(false))];
        state.held = Some(Held::Battery);
        drop(state);
        assert!(shared.next().is_none());
        assert!(running::load_later(&shared.dir, "here").is_empty());
        // Nor does it push away the note of a run that broke off.
        let mut state = shared.state();
        state.held = None;
        let broken = Order {
            job_id: 2,
            broken: 1,
            ..order(true)
        };
        state.queue = VecDeque::from([(None, broken)]);
        state.after_pause = vec![(Instant::now(), order(true))];
        shared.requeue_paused(&mut state);
        assert_eq!(state.queue[0].1.job_id, 2);
    }

    /// Only one backup has its note at a time, so the one that was interrupted goes first.
    #[tokio::test]
    async fn what_was_interrupted_goes_on_before_what_waited_for_the_pause() {
        let dir = TempDir::new("service-pause-first");
        let shared = late(&dir);
        let order = |kind| Order {
            job_id: 1,
            kind,
            trigger: Trigger::Manual,
            until: None,
            after: None,
            broken: 0,
            hand: true,
        };
        *shared.interrupted.lock().unwrap() = Some((order(BackupKind::Full), None));
        shared.set_jobs(vec![job(true)]);
        let later = order(BackupKind::Incremental);
        shared.state().after_pause = vec![(Instant::now(), later)];
        assert!(shared.next().is_none(), "not yet");
        let (_stop, shutdown) = watch::channel(false);
        shared.resume(&api(), &shutdown).await;
        for kind in [BackupKind::Full, BackupKind::Incremental] {
            let Some(Task::Backup(None, _, taken)) = shared.next() else {
                panic!("{kind:?}");
            };
            assert_eq!(taken.kind, kind);
        }
    }

    /// Neither another backup nor a restart makes the agent forget it, also when the admin ordered
    /// it of a job that is switched off.
    #[test]
    fn a_backup_for_after_the_pause_is_kept_until_it_begins() {
        let dir = TempDir::new("service-pause-kept");
        let shared = late(&dir);
        let order = |job_id| Order {
            job_id,
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
            until: None,
            after: Some(5),
            broken: 0,
            hand: true,
        };
        shared.after_pause(&job(false), order(1), PausedBy::Admin, Instant::now());
        shared.note_running(&order(2), Some(9));
        running::clear(&shared.dir);
        assert!(running::load_later(&shared.dir, "there").is_empty());
        let kept = running::load_later(&shared.dir, "here");
        assert_eq!(kept, [order(1)]);
        let shared = late(&dir);
        shared.set_jobs(vec![job(false)]);
        let later = kept.into_iter().map(|order| (Instant::now(), order));
        shared.state().after_pause = later.collect();
        let Some(Task::Backup(None, _, taken)) = shared.next() else {
            panic!("it is made");
        };
        assert_eq!(taken.after, Some(5));
        assert_eq!(running::load_later(&shared.dir, "here").len(), 1);
        shared.note_running(&taken, None);
        assert!(running::load_later(&shared.dir, "here").is_empty());
    }

    #[test]
    fn the_morning_is_six_o_clock() {
        let zone = TimeZone::UTC;
        let at = |text: &str| minutes_to_morning(text.parse().unwrap(), &zone);
        assert_eq!(at("2026-12-24T22:00:00Z"), 8 * 60);
        assert_eq!(at("2026-12-24T03:00:00Z"), 3 * 60);
        assert_eq!(at("2026-12-24T04:30:00Z"), 90);
        assert_eq!(at("2026-12-24T06:00:00Z"), 24 * 60);
        assert_eq!(at("2026-12-24T12:30:00Z"), 17 * 60 + 30);
    }

    /// The missed time is full. A backup by hand while the schedule waits, also one that begins before
    /// the schedule is looked at again, stands for it when it reads as much.
    #[test]
    fn a_backup_by_hand_that_reads_as_much_stands_for_the_missed_time() {
        for held in [None, Some(Held::Battery)] {
            let dir = TempDir::new("service-hand-full");
            let shared = late(&dir);
            shared.hold(held);
            assert_eq!(shared.enqueue(7, 1, BackupKind::Full), None);
            let Some(Task::Backup(Some(7), _, order)) = shared.next() else {
                panic!("the order waits");
            };
            assert!(order.until.is_some(), "{held:?}");
            shared.settle(order, false);
            shared.hold(None);
            shared.enqueue_due();
            assert!(shared.next().is_none(), "nothing is left to make up");
        }
    }

    #[test]
    fn a_backup_by_hand_that_reads_less_leaves_the_missed_time() {
        let dir = TempDir::new("service-hand-less");
        let shared = late(&dir);
        assert_eq!(shared.enqueue(7, 1, BackupKind::Incremental), None);
        let Some(Task::Backup(Some(7), _, order)) = shared.next() else {
            panic!("the order waits");
        };
        assert_eq!(order.until, None);
        shared.settle(order, false);
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 1);
    }

    #[test]
    fn a_withdrawn_order_leaves_the_missed_time_due() {
        let dir = TempDir::new("service-hand-withdrawn");
        let shared = late(&dir);
        shared.hold(Some(Held::Metered));
        assert_eq!(shared.enqueue(7, 1, BackupKind::Full), None);
        let Some(Task::Backup(Some(7), _, order)) = shared.next() else {
            panic!("the order waits");
        };
        assert!(order.until.is_some());
        // The server says at its beginning that the admin took it back.
        shared.settle(order, true);
        shared.hold(None);
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 1);
    }

    #[test]
    fn a_change_of_why_the_schedule_waits_is_noted_once() {
        let battery = Some(Held::Battery);
        let began = held_note(None, battery).unwrap();
        assert!(began.contains("battery"), "{began}");
        assert_eq!(held_note(battery, battery), None);
        assert_eq!(held_note(None, None), None);
        assert!(held_note(battery, Some(Held::Metered)).is_some());
        assert!(held_note(battery, None).is_some());
    }

    /// Its snapshot must count like every other one of the schedule.
    #[test]
    fn a_missed_time_makes_a_wish_that_waits_one_of_the_schedule() {
        let dir = TempDir::new("service-ask-due");
        let shared = late(&dir);
        assert_eq!(shared.ask(1, Instant::now()), Asked::Queued);
        // As much as the schedule wants, or it would get a backup of its own.
        shared.state().queue[0].1.kind = BackupKind::Full;
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 1);
        let Some(Task::Backup(None, _, order)) = shared.next() else {
            panic!("the backup waits");
        };
        assert_eq!(order.trigger, Trigger::Schedule);
        assert!(order.until.is_some());
    }

    #[test]
    fn the_schedule_waits_while_the_device_holds_back_and_is_made_up_once() {
        let dir = TempDir::new("service-held");
        let shared = late(&dir);
        // Queued before the computer went on its battery.
        shared.enqueue_due();
        shared.hold(Some(Held::Battery));
        assert!(shared.next().is_none());
        shared.enqueue_due();
        assert!(shared.next().is_none(), "nothing of the schedule begins");
        assert_eq!(shared.ask(1, Instant::now()), Asked::Queued);
        let Some(Task::Backup(None, _, order)) = shared.next() else {
            panic!("what is ordered by hand begins at once");
        };
        assert_eq!(order.trigger, Trigger::Local);
        shared.hold(None);
        shared.enqueue_due();
        shared.enqueue_due();
        assert_eq!(shared.state().queue.len(), 1);
    }

    #[test]
    fn an_order_of_the_admin_that_takes_in_a_missed_time_does_not_wait() {
        let dir = TempDir::new("service-held-admin");
        let shared = late(&dir);
        shared.enqueue_due();
        let taken = shared.enqueue(7, 1, BackupKind::Full);
        assert_eq!(taken, Some(CommandResult::Done));
        shared.hold(Some(Held::Metered));
        assert!(shared.next().is_some());
    }

    #[test]
    fn an_order_taken_stays_when_the_schedule_is_switched_off() {
        let dir = TempDir::new("service-off");
        let shared = late(&dir);
        shared.enqueue_due();
        let taken = shared.enqueue(7, 1, BackupKind::Full);
        assert_eq!(taken, Some(CommandResult::Done));
        shared.set_jobs(vec![job(false)]);
        assert!(shared.next().is_some());

        let shared = late(&TempDir::new("service-off-alone"));
        shared.enqueue_due();
        shared.set_jobs(vec![job(false)]);
        assert!(shared.next().is_none());
    }

    fn code(result: Option<CommandResult>) -> String {
        match result {
            Some(CommandResult::Failed {
                reason: Some(reason),
                ..
            }) => reason.code,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_update_needs_an_installation_that_can_check_it() {
        let dir = TempDir::new("service-update-none");
        let shared = late(&dir);
        let refused = code(shared.order_update(5, "99.0.0".into()));
        assert!(refused.starts_with("update_"), "{refused}");
        // The version that runs is the one asked for: done, whoever asks again.
        let own = update::base(VERSION).to_owned();
        assert_eq!(shared.order_update(6, own), Some(CommandResult::Done));
        assert!(shared.state().working.is_empty());
    }

    #[test]
    fn an_update_waits_for_backups_restores_and_owed_programs() {
        let dir = TempDir::new("service-update-waits");
        let mut shared = late(&dir);
        shared.upkeep.release = Some(crate::update::Release {
            keys: vec![[0; 32]],
            target: "linux-x86_64".parse().unwrap(),
            program: dir.path().join("agent"),
            tray: None,
            data: dir.path().to_owned(),
        });
        shared.enqueue(1, 1, BackupKind::Full);
        assert_eq!(shared.order_update(5, "99.0.0".into()), None);
        assert_eq!(shared.order_update(5, "99.0.0".into()), None);
        assert_eq!(shared.state().working, [1, 5]);
        // The runner updates only when nothing is left to take.
        assert!(matches!(shared.next(), Some(Task::Backup(..))));
        assert!(shared.next().is_none());
        running::owe(dir.path(), &running::Owed::new("after", "Test")).unwrap();
        assert!(!shared.update_due(), "a program is owed");
        running::paid(dir.path(), &running::Owed::new("after", "Test")).unwrap();
        interrupted(&shared, 0, None);
        assert!(!shared.update_due(), "a backup goes on first");
        *shared.interrupted.lock().unwrap() = None;
        assert!(shared.update_due());
    }
}
