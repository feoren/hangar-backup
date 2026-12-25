//! The pause of the backups: made here, told to the server, and what waits until it is over.

use super::parts;
use super::state::{has_programs, Shared, State, HOOK_GAP};
use crate::api::{Api, ApiError};
use crate::ask::{Asked, PauseFor};
use crate::backup::Order;
use crate::control::Control;
use crate::status::Paused;
use crate::{log, running};
use hangar_backup_protocol::ease::{PauseRequest, PausedBy, MAX_PAUSE_MINUTES};
use hangar_backup_protocol::Job;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _, ZonedDateTime};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::watch;

impl Shared {
    /// What the icon is told about the pause.
    pub(super) fn show_pause(&self, state: &mut State) {
        let until = self.pause.until();
        let shown = until.map(|until| Paused {
            until: until.map(|ms| ms / 1000),
        });
        state.board.set_pause(self.pause.takes(), shown);
    }

    /// Somebody at this computer pauses the backups, or goes on with `None`.
    pub(super) fn ask_pause(&self, pause: Option<PauseFor>) -> Asked {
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
    pub(super) fn after_pause(&self, job: &Job, order: Order, by: PausedBy, not_before: Instant) {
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

    pub(super) fn requeue_paused(&self, state: &mut State) {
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
pub(super) fn minutes_to_morning(now: Timestamp, zone: &TimeZone) -> u32 {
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
pub(super) async fn tell_pause(shared: Arc<Shared>, api: Api, shutdown: watch::Receiver<bool>) {
    let mut stopped = shutdown.clone();
    let mut answered = shared.answered.subscribe();
    loop {
        parts::step(&shared.dir, parts::PAUSES);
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
