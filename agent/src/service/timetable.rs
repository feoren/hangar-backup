//! The look at the schedule: what is due, which drive is there, what the device's limits hold
//! back and when the computer is woken.

use super::parts;
use super::state::{noted, Shared};
use crate::backup::Order;
use crate::power::{self, Conditions};
use crate::schedule::thoroughness;
use crate::status::Held;
use crate::{drives, log, running};
use hangar_backup_protocol::agent::DeviceLimits;
use hangar_backup_protocol::ease::Drive;
use hangar_backup_protocol::{Job, Trigger};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// How long the schedule waits for the drives to answer.
const ASK_DRIVES: Duration = Duration::from_secs(1);

impl Shared {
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

    /// Notes what keeps the schedule waiting, and tells the icon when a backup waits for it.
    pub(super) fn hold(&self, held: Option<Held>) {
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
    pub(super) fn give_up(&self, orders: Vec<Order>) {
        for order in orders {
            self.note_not_later(&order);
            noted(self.connections().given_up(order.job_id));
        }
    }

    /// Takes the jobs whose drive is there into the queue. Limits of the device put them off like
    /// a schedule.
    pub(super) async fn enqueue_connected(&self) {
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

    pub(super) fn connect(&self, waiting: &[Job], drives: &[Drive]) {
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
    pub(super) fn enqueue_due(&self) {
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
}

/// The line of the log when what keeps the schedule waiting changes. No job is named.
pub(super) fn held_note(before: Option<Held>, now: Option<Held>) -> Option<&'static str> {
    if before == now {
        return None;
    }
    Some(match now {
        Some(Held::Battery) => "scheduled backups wait: the computer runs on battery",
        Some(Held::Metered) => "scheduled backups wait: the connection is metered",
        None => "scheduled backups no longer wait",
    })
}

pub(super) async fn conditions(limits: DeviceLimits) -> Conditions {
    match limits.wait_on_battery || limits.wait_on_metered {
        // Asking the system may take a moment.
        true => tokio::task::spawn_blocking(power::conditions)
            .await
            .unwrap_or_default(),
        false => Conditions::default(),
    }
}

/// Looks at the schedule until the agent stops.
pub(super) async fn keep_schedule(
    shared: Arc<Shared>,
    interval: Duration,
    shutdown: watch::Receiver<bool>,
) {
    let mut stopped = shutdown.clone();
    while tokio::time::timeout(interval, stopped.wait_for(|stop| *stop))
        .await
        .is_err()
    {
        parts::step(&shared.dir, parts::SCHEDULE);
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
