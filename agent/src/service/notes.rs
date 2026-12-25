//! What is written down, so that a restart forgets neither a backup nor a run of programs.

use super::state::{has_programs, noted, Shared, HOOK_GAP, MAX_RUNS};
use crate::api::Api;
use crate::backup::Order;
use crate::control::Control;
use crate::shared::Said;
use crate::{log, running};
use hangar_backup_protocol::agent::{FinishRun, Progress};
use hangar_backup_protocol::{reason, Job, RunState, RunStats};
use jiff::Timestamp;
use std::collections::HashMap;
use std::path::Path;
use std::sync::PoisonError;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// When the programs of each job ran, as an earlier agent noted it: a restart, which any user may
/// cause, does not let them run sooner. A time that is still to come counts as now.
pub(super) fn programs_ran(dir: &Path) -> HashMap<i64, Instant> {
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

impl Shared {
    /// The programs of the job are about to run, or just did. Noted before, too, so that a restart in
    /// between does not hide it.
    pub(super) fn programs_run(&self, job: &Job) {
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
    pub(super) fn ended(&self, job_id: i64, now: Instant) {
        self.state().ran.insert(job_id, now);
    }

    /// Until the interrupted backup is in the queue nothing of the schedule joins it, which would
    /// make a second run of the same.
    pub(super) fn goes_on_first(&self) -> bool {
        let interrupted = self.interrupted.lock();
        interrupted
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Notes the backup that runs, see [`running`]. Without the note it does not go on after a
    /// restart, and the schedule makes it up.
    pub(super) fn note_running(&self, order: &Order, run_id: Option<i64>) {
        if let Err(error) = running::save(&self.dir, &self.origin, order, run_id) {
            log(format!("the running backup cannot be noted: {error}"));
            return;
        }
        // Only now: at every moment one of the two notes is there.
        self.note_not_later(order);
    }

    pub(super) fn note_later(&self, order: &Order) {
        let _alone = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = running::put_off_until_later(&self.dir, &self.origin, order) {
            log(format!(
                "the backup after the pause cannot be noted: {error}"
            ));
        }
    }

    pub(super) fn note_not_later(&self, order: &Order) {
        let _alone = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = running::no_longer_later(&self.dir, order) {
            log(format!("the note of a backup after a pause stays: {error}"));
        }
    }

    /// The backup an earlier agent was in the middle of goes on: its run is told as failed, and a
    /// new one goes on where it was. Not when the job is gone or was switched off, nor after
    /// [`MAX_RUNS`] runs; an admin who cancelled it is heard by the server, which starts none after.
    pub(super) async fn resume(&self, api: &Api, shutdown: &watch::Receiver<bool>) {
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
                expected: None,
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
}
