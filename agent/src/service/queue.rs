//! How backups and restores get into the queue and leave it again, whoever orders them.

use super::parts;
use super::state::{noted, Restoring, Shared, State, Task};
use crate::ask::{Asked, Channel, Wish};
use crate::backup::Order;
use crate::shared::Said;
use crate::{log, running};
use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::{reason, BackupKind, Job, Trigger};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

const MAX_TAKEN: usize = 1000;
/// Between two backups of a job that somebody at the computer asks for: any program of any user may
/// ask, and each one makes a snapshot on the server.
pub(super) const ASK_GAP: Duration = Duration::from_secs(60);

/// Between two tries to open the channel to the icon while somebody else holds its name.
const LISTEN_AGAIN: Duration = Duration::from_secs(30);

impl Shared {
    /// Takes a job into the queue. The command stays open until the backup begins, so the admin sees
    /// that it waits and can withdraw it. A job that runs is taken all the same: the server only
    /// orders it when the run is over there, whatever this side thinks.
    pub(super) fn enqueue(
        &self,
        command: i64,
        job_id: i64,
        kind: BackupKind,
    ) -> Option<CommandResult> {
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
    pub(super) fn ask(&self, job_id: i64, now: Instant) -> Asked {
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

    /// An order to update; kept in `working` while it waits.
    pub(super) fn order_update(&self, command: i64, version: String) -> Option<CommandResult> {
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
    pub(super) fn update_due(&self) -> bool {
        self.upkeep.pending().is_some() && !self.goes_on_first() && !running::to_run(&self.dir)
    }

    /// After the last try of an order. With `again` its time is due once more: the agent was stopped
    /// in the middle, or the admin took back the order that stood for it.
    pub(super) fn settle(&self, order: Order, again: bool) {
        let mut state = self.state();
        match order.until {
            Some(_) if again => state.clock.drop(order.job_id),
            Some(until) => noted(state.clock.done(order.job_id, until)),
            None => {}
        }
    }

    /// The result when there already is one that got lost on the way.
    pub(super) fn enqueue_restore(&self, command: i64, order: Restoring) -> Option<CommandResult> {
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

    pub(super) fn next(&self) -> Option<Task> {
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

/// Takes the wishes from the icon until the agent stops. The backups go on without it; the icon then
/// offers no start.
pub(super) async fn listen(
    shared: Arc<Shared>,
    dir: PathBuf,
    public: bool,
    shutdown: watch::Receiver<bool>,
) {
    let mut stopped = shutdown.clone();
    let mut told = false;
    loop {
        parts::step(&dir, parts::ICON);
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
