//! `run`: polls the server, answers its commands and works through the queue of restores and backup
//! runs, one after the other: a backup of files that are just being restored would be worth little.

use crate::connected::Connections;
use crate::running;
use crate::shared::Said;
use crate::{drives, folders};
use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::ease::Drive;
use hangar_backup_protocol::reason;
use hangar_backup_protocol::RunStats;
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::{
    Action, Command, CommandResult, DeviceLimits, ImageRestoreOrder, Progress, RestoreOrder,
};
use hangar_backup_protocol::{BackupKind, Job, RunState, Trigger};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use tokio::sync::{mpsc, watch, Notify};
use tokio::task::JoinHandle;

use crate::access::{Access, AccessError, Readers};
use crate::api::{Api, ApiError};
use crate::ask::{Asked, Channel};
use crate::backup::{self, Order, RunError};
use crate::control::Control;
use crate::power::{self, Conditions};
use crate::schedule::{thoroughness, Clock};
use crate::status::{write_server, Board, Held, Outcome, Server};
use crate::system::own_places;
use crate::trial::Trial;
use crate::{browse, hooks, image_restore, log, restore, trial, Settings};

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
}

impl State {
    /// Tells the icon whose backup waits. After every change of the queue that it should see at once;
    /// the look at the schedule catches up on the others.
    fn note_waiting(&mut self) {
        let queued = self.queue.iter().map(|(_, order)| order.job_id);
        let waiting = queued
            .chain(self.current)
            .filter(|job| !self.board.is_running(*job))
            .collect();
        self.board.set_waiting(waiting);
    }

    /// Takes what only the schedule wants out of the queue while the schedule waits. It is due
    /// again, once, when the reason is gone.
    /// Returns the jobs whose order was given up.
    fn drop_held(&mut self) -> Vec<i64> {
        let mut dropped = Vec::new();
        if self.held.is_none() {
            return dropped;
        }
        let clock = &mut self.clock;
        self.queue.retain(|(_, order)| {
            if !order.hand {
                clock.drop(order.job_id);
                dropped.push(order.job_id);
            }
            order.hand
        });
        dropped
    }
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
    Backup(Option<i64>, Job, Order),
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
    /// The jobs that wait for their drive.
    connections: Mutex<Connections>,
    /// The question for the drives that is still open, as a dead drive keeps it.
    asking: Mutex<Option<JoinHandle<Vec<Drive>>>>,
    /// Held by each thread that asks for the folders.
    listing: Arc<()>,
    /// Where the icon reads.
    status_dir: PathBuf,
    /// Told after every poll the server answered.
    answered: watch::Sender<()>,
    /// Held by the thread that writes a restore, also one that was left behind.
    restoring: restore::Lane,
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
        let method = job.settings.method.kind();
        let whole = job.settings.image.is_some();
        let hooks = job.settings.hooks.as_ref();
        let hooked = hooks.is_some_and(|hooks| hooks.before.is_some() || hooks.after.is_some());
        let waits = state.queue.iter().any(|(_, order)| order.job_id == job_id);
        if waits || state.current == Some(job_id) {
            return Asked::Busy;
        }
        let ran = state.ran.get(&job_id);
        if hooked && ran.is_some_and(|ran| now.saturating_duration_since(*ran) < HOOK_GAP) {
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
        }
    }

    /// The backup an earlier agent was in the middle of goes on: its run is told as failed, and a
    /// new one goes on where it was. Not when the job is gone or switched off, nor after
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
                .any(|job| job.id == order.job_id && job.settings.enabled);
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
        state.queue.push_front((None, again));
        self.wake.notify_one();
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
        let due = state.clock.has_due(Timestamp::now(), &TimeZone::system());
        state.board.set_held(held.filter(|_| due));
    }

    /// Jobs whose drive is to be heeded anew: their order was dropped before it began.
    fn give_up(&self, jobs: Vec<i64>) {
        for job in jobs {
            noted(self.connections().given_up(job));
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
            let busy = state.current == Some(job.id)
                || state.queue.iter().any(|(_, order)| order.job_id == job.id);
            if !due || busy || state.held.is_some() {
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
            state.queue.push_back((None, order));
            self.wake.notify_one();
        }
    }

    /// Takes the backups whose time has come into the queue.
    fn enqueue_due(&self) {
        let mut state = self.state();
        // Until the server has named the jobs nothing can begin. They are late meanwhile.
        // While the schedule waits, the times stay open and count as one later.
        if state.jobs.is_empty() || state.held.is_some() || self.goes_on_first() {
            return;
        }
        for due in state.clock.due(Timestamp::now(), &TimeZone::system()) {
            // One that waits and reads as much does for both.
            let waits = |(_, order): &&mut (Option<i64>, Order)| {
                order.job_id == due.job_id && thoroughness(order.kind) >= thoroughness(due.kind)
            };
            if let Some((_, order)) = state.queue.iter_mut().find(waits) {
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
        // Also a run of the schedule that broke off and was to go on.
        let dropped = state.drop_held();
        self.give_up(dropped);
        let task = Self::take(&mut state);
        if let Some(Task::Backup(_, job, _)) = &task {
            state.current = Some(job.id);
        }
        state.note_waiting();
        task
    }

    fn take(state: &mut State) -> Option<Task> {
        if let Some((command, order)) = state.restores.pop_front() {
            return Some(Task::Restore(command, order));
        }
        while let Some((command, mut order)) = state.queue.pop_front() {
            // Disabled meanwhile: that stops the schedule and whoever sits at the device, not what
            // the admin orders.
            let wanted = |job: &&Job| {
                job.id == order.job_id && (order.trigger == Trigger::Manual || job.settings.enabled)
            };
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
                return Some(Task::Backup(command, job, order));
            }
            state.clock.drop(order.job_id);
            // Comes again and is answered then.
            state.working.retain(|id| Some(*id) != command);
            state.taken.retain(|id| Some(*id) != command);
        }
        None
    }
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
                let answer = |job| shared.ask(job, Instant::now());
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

/// Looks at the schedule until the agent stops.
async fn keep_schedule(shared: Arc<Shared>, interval: Duration, shutdown: watch::Receiver<bool>) {
    let mut stopped = shutdown.clone();
    while tokio::time::timeout(interval, stopped.wait_for(|stop| *stop))
        .await
        .is_err()
    {
        let limits = shared.state().limits;
        let now = match limits.wait_on_battery || limits.wait_on_metered {
            // Asking the system may take a moment.
            true => tokio::task::spawn_blocking(power::conditions)
                .await
                .unwrap_or_default(),
            false => Conditions::default(),
        };
        shared.hold(power::holds(limits, now));
        shared.enqueue_due();
        shared.enqueue_connected().await;
        let mut state = shared.state();
        state.note_waiting();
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
    // The file is looked at and read through one handle: a server named in a file that others could
    // change is not to be trusted with the data or the orders.
    let (access, readers) = Access::load_protected(&settings.dir)?;
    if readers == Readers::Others {
        log("the access file can be read by others than the system and the administrators".into());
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
    let shared = Arc::new(Shared {
        dir: settings.dir.clone(),
        interrupted: Mutex::new(running::load(&settings.dir, &origin)),
        origin: origin.clone(),
        connections: Mutex::new(Connections::load(&settings.dir, &origin)),
        asking: Mutex::new(None),
        listing: Default::default(),
        status_dir: settings.status_dir.clone(),
        state: Mutex::new(State {
            jobs: Vec::new(),
            clock: Clock::load(&settings.dir, &origin),
            board: Board::load(&settings.dir, &settings.status_dir, &origin, public)?,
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
        }),
        wake: Notify::new(),
        answered: watch::channel(()).0,
        restoring: Default::default(),
    });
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
    log(format!(
        "connected as device {} to {}",
        access.device_id, access.address
    ));

    let result = poll_loop(&api, &shared, &shutdown, &mut fatal, &fatal_sender).await;
    // Whatever ended the polling, the runner ends too; a run in progress is told to stop.
    stop_sender.send_replace(true);
    let _ = runner.await;
    let _ = schedule.await;
    if let Some(asking) = asking {
        let _ = asking.await;
    }
    shared.state().board.leave();
    watcher.abort();
    result.map_err(ServiceError::from)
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
                    let rate = config.limits.is_valid();
                    api.limit_upload(config.limits.upload_kib_per_second.filter(|_| rate));
                    api.send_reasons(config.takes_reasons);
                    shared.set_limits(config.limits);
                    shared.set_jobs(config.jobs);
                    shared.resume(api, shutdown).await;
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
        }
    }
}

async fn list_folders(
    api: Api,
    shared: Arc<Shared>,
    shutdown: watch::Receiver<bool>,
    fatal: mpsc::UnboundedSender<ApiError>,
    command: i64,
) {
    // Behind a dead drive a thread stays for good: so many are left there, and no more.
    let told = match Arc::strong_count(&shared.listing) > MAX_LISTING {
        true => None,
        false => {
            let (dir, lane) = (shared.dir.clone(), shared.listing.clone());
            let listed = tokio::task::spawn_blocking(move || {
                let _lane = lane;
                CommandResult::Folders {
                    folders: folders::known(&dir),
                    drives: drives::list(),
                }
            });
            let limit = api.timing().listing_limit;
            tokio::time::timeout(limit, listed).await.ok()
        }
    };
    let result = told.and_then(Result::ok).unwrap_or_else(|| {
        let text = "The computer does not answer what folders and drives it has.";
        Said::about(reason::AGENT_FAILED, text, text).failed()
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
    let listed = tokio::task::spawn_blocking(move || browse::list(path.as_deref())).await;
    if let Ok(result) = listed {
        deliver(&api, &shutdown, &fatal, command, &result).await;
    }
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
    let ended = match order {
        Restoring::Files(order) => {
            restore::execute(api, command, order, control, places, lane).await
        }
        Restoring::Trial(order) => {
            let dir = shared.dir.clone();
            trial::execute(api, command, order, control, dir, lane).await
        }
        Restoring::Image(order) => {
            image_restore::execute(api, command, order, control, places).await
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
        let control = Control::new(shutdown.clone());
        // Before the server is asked: an order it has heard about is not given a second time.
        shared.note_running(&order, None);
        let begun = |run_id| {
            shared.note_running(&order, Some(run_id));
            shared.state().board.begin(&job);
        };
        let place = shared.connections().place(job.id);
        let dir = &shared.dir;
        let ended = backup::execute(&api, &job, order, control, dir, place, begun).await;
        shared.ended(job.id, Instant::now());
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
            Err(RunError::BrokeOff { run_id, error }) if order.broken + 1 < MAX_RUNS => {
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
                shared.state().queue.push_front((None, again));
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

    /// An agent whose one job has missed a time.
    fn late(dir: &TempDir) -> Shared {
        let long_ago = Timestamp::UNIX_EPOCH;
        let mut clock = Clock::load(dir.path(), "here");
        clock.set_jobs(&[job(true)], long_ago).unwrap();
        let shared = Shared {
            dir: dir.path().to_owned(),
            origin: "here".into(),
            interrupted: Mutex::new(None),
            connections: Mutex::new(Connections::load(dir.path(), "here")),
            asking: Mutex::new(None),
            listing: Default::default(),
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
            }),
            wake: Notify::new(),
            answered: watch::channel(()).0,
            restoring: Default::default(),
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
}
