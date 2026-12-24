//! Waking the computer from sleep for its schedule.
//!
//! One alarm before the next time of the schedule, the computer kept awake around it and while a
//! backup runs. Windows and macOS go back to sleep by themselves once nothing holds them; Linux
//! does not, so there the agent suspends a computer again that it woke itself and nobody uses.
//! Only the agent's own alarm is ever set or removed.
//!
//! What the systems document (checked 2026-12-24):
//! - Windows: a waitable timer with `fResume` wakes from S3 and S4; a computer that woke by
//!   itself sleeps again after the unattended idle timeout of at least 2 minutes unless a thread
//!   holds `ES_SYSTEM_REQUIRED` (learn.microsoft.com, "SetWaitableTimer", "System Wake-up
//!   Events"). The timer ends with the process. That it also wakes a Modern Standby computer is
//!   [UNVERIFIED], so those are not offered waking.
//! - Linux: a `timerfd` on `CLOCK_REALTIME_ALARM` wakes a suspended system and needs
//!   `CAP_WAKE_ALARM` (timerfd_create(2)); it ends with the process. Unlike the single
//!   `/sys/class/rtc/rtc0/wakealarm` it takes nothing from other programs. Nothing suspends the
//!   system again afterwards (systemd.timer(5), `WakeSystem=`).
//! - macOS: `pmset schedule wake` with an owner, as root (pmset(1)); the entry stays until its
//!   time, so it is removed by owner and date. That the Mac goes back to sleep after it and that
//!   `caffeinate` holds it awake after such a wake are [UNVERIFIED].

use std::io;
use std::time::Duration;

use hangar_backup_protocol::agent::DeviceLimits;
use jiff::{SignedDuration, Timestamp};

use crate::log;

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::System;
#[cfg(target_os = "macos")]
use macos::System;
#[cfg(windows)]
use windows::System;

/// So long before its time the computer wakes: the network has to come up.
const LEAD: SignedDuration = SignedDuration::from_mins(1);
/// So long after it the computer is held awake for the backup to begin.
const HOLD: SignedDuration = SignedDuration::from_mins(3);
/// How long a computer that the agent woke has nothing to do before it is suspended again.
const IDLE: SignedDuration = SignedDuration::from_mins(2);
/// After so long a backup that still waits, for the server, keeps no computer awake.
const PATIENCE: SignedDuration = SignedDuration::from_mins(30);

/// The time of the schedule to wake for, if any. `next` names the first one after a moment. During a
/// pause the computer is left asleep: with an end, the first time after it counts. `pause` is what
/// [`crate::pause::Book::until`] says, so also one made at this computer.
pub fn target(
    pause: Option<Option<i64>>,
    limits: DeviceLimits,
    on_battery: bool,
    now: Timestamp,
    next: impl FnOnce(Timestamp) -> Option<Timestamp>,
) -> Option<Timestamp> {
    if limits.wait_on_battery && on_battery {
        return None;
    }
    let from = match pause {
        None => now,
        Some(until_ms) => Timestamp::from_millisecond(until_ms?).ok()?.max(now),
    };
    next(from)
}

/// Holds the computer awake until it is dropped.
pub type Awake = Box<dyn Send>;

/// What waking needs of the system.
pub trait Machine: Send {
    /// Sets the agent's one alarm, or removes it.
    fn set_alarm(&mut self, at: Option<Timestamp>) -> io::Result<()>;
    /// `unattended`: nobody is there, so also what would suspend on purpose is held off.
    fn keep_awake(&mut self, unattended: bool) -> io::Result<Awake>;
    /// How long the computer has been suspended since it started, where the agent has to suspend
    /// it again itself; `None` where the system does that.
    fn slept(&self) -> Option<Duration>;
    /// Whether no person is signed in. In doubt `false`.
    fn nobody_there(&self) -> bool;
    fn suspend(&mut self) -> io::Result<()>;
}

/// A wake by the agent's alarm that has not yet ended in sleep again.
#[derive(Debug, Clone, Copy)]
struct Woken {
    since: Timestamp,
    idle_since: Option<Timestamp>,
}

/// Keeps the alarm, looked at with every look at the schedule.
pub struct Waker<M = System> {
    machine: M,
    /// What the machine was told last; `None` before the first time.
    set: Option<Option<Timestamp>>,
    /// The time of the schedule the alarm is for.
    target: Option<Timestamp>,
    /// The one whose alarm has rung.
    rang: Option<Timestamp>,
    hold: Option<(Awake, Timestamp)>,
    slept: Option<Duration>,
    woken: Option<Woken>,
    failed: bool,
}

impl<M: Machine> Waker<M> {
    pub fn new(machine: M) -> Self {
        let slept = machine.slept();
        Self {
            machine,
            set: None,
            target: None,
            rang: None,
            hold: None,
            slept,
            woken: None,
            failed: false,
        }
    }

    /// `busy`: a backup or a restore runs or waits, or a program is still owed.
    pub fn tick(&mut self, now: Timestamp, target: Option<Timestamp>, busy: bool) {
        let rung = self
            .target
            .filter(|at| now >= *at - LEAD && self.rang != Some(*at));
        self.notice_wake(now, rung);
        if let Some(at) = rung {
            self.rang = rung;
            let until = at + HOLD;
            if now <= until && self.hold.is_none() {
                self.hold = self.awake_for_backup().map(|awake| (awake, until));
            }
        }
        if self.hold.as_ref().is_some_and(|(_, until)| now > *until) {
            self.hold = None;
        }
        self.arm(now, target);
        self.sleep_again(now, busy);
    }

    /// For the time of a backup.
    pub fn awake_for_backup(&mut self) -> Option<Awake> {
        match self.machine.keep_awake(self.woken.is_some()) {
            Ok(awake) => Some(awake),
            Err(error) => {
                log(format!("the computer cannot be kept awake: {error}"));
                None
            }
        }
    }

    fn notice_wake(&mut self, now: Timestamp, rung: Option<Timestamp>) {
        let slept = self.machine.slept();
        let grew = match (self.slept, slept) {
            (Some(before), Some(after)) => after > before + Duration::from_secs(5),
            _ => false,
        };
        self.slept = slept;
        if !grew {
            return;
        }
        // Whoever woke it at another time wants it awake.
        let by_alarm = rung.is_some_and(|at| now <= at + IDLE);
        self.woken = (by_alarm && self.machine.nobody_there()).then_some(Woken {
            since: now,
            idle_since: None,
        });
    }

    fn arm(&mut self, now: Timestamp, target: Option<Timestamp>) {
        // Within the lead the alarm would ring at once: it has.
        let alarm = target.map(|at| (at - LEAD).max(now + SignedDuration::from_secs(5)));
        let known = target.is_some() && target == self.target;
        if known || self.set == Some(None) && alarm.is_none() {
            return;
        }
        self.target = target;
        match self.machine.set_alarm(alarm) {
            Ok(()) => {
                self.set = Some(alarm);
                self.failed = false;
            }
            Err(error) => {
                // Tried again with the next look, told once.
                if !std::mem::replace(&mut self.failed, true) {
                    log(format!("the wake alarm cannot be set: {error}"));
                }
                self.target = None;
                self.set = None;
            }
        }
    }

    fn sleep_again(&mut self, now: Timestamp, busy: bool) {
        let Some(mut woken) = self.woken else {
            return;
        };
        if !self.machine.nobody_there() {
            self.woken = None;
            return;
        }
        let working = busy && now < woken.since + PATIENCE;
        if working || self.hold.is_some() {
            woken.idle_since = None;
        } else {
            let since = *woken.idle_since.get_or_insert(now);
            if now >= since + IDLE {
                self.woken = None;
                log("suspending the computer again, which was woken for its backup".into());
                if let Err(error) = self.machine.suspend() {
                    log(format!("the computer stays awake: {error}"));
                }
                return;
            }
        }
        self.woken = Some(woken);
    }
}

impl Default for Waker {
    fn default() -> Self {
        Self::new(System::default())
    }
}

/// Whether this computer and the rights of this program can wake it.
pub fn supported() -> bool {
    System::supported()
}

/// Removes what the agent left in the system; only macOS keeps an alarm beyond the program.
pub fn remove_all() {
    if let Err(error) = System::default().set_alarm(None) {
        log(format!("the wake alarm cannot be removed: {error}"));
    }
}

#[cfg(test)]
mod tests;
