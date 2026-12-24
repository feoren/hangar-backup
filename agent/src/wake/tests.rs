use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use super::*;

#[derive(Default)]
struct Fake {
    alarms: Vec<Option<Timestamp>>,
    /// How many guards are held.
    held: Arc<AtomicUsize>,
    unattended: Vec<bool>,
    slept: Option<Duration>,
    somebody: bool,
    suspended: usize,
    broken: bool,
}

struct Guard(Arc<AtomicUsize>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Machine for Fake {
    fn set_alarm(&mut self, at: Option<Timestamp>) -> io::Result<()> {
        if self.broken {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.alarms.push(at);
        Ok(())
    }

    fn keep_awake(&mut self, unattended: bool) -> io::Result<Awake> {
        self.unattended.push(unattended);
        self.held.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Guard(self.held.clone())))
    }

    fn slept(&self) -> Option<Duration> {
        self.slept
    }

    fn nobody_there(&self) -> bool {
        !self.somebody
    }

    fn suspend(&mut self) -> io::Result<()> {
        self.suspended += 1;
        Ok(())
    }
}

fn at(time: &str) -> Timestamp {
    format!("2026-12-24T{time}Z").parse().unwrap()
}

fn held(waker: &Waker<Fake>) -> usize {
    waker.machine.held.load(Ordering::SeqCst)
}

fn linux() -> Waker<Fake> {
    Waker::new(Fake {
        slept: Some(Duration::ZERO),
        ..Fake::default()
    })
}

#[test]
fn nothing_wakes_in_a_pause_or_on_a_held_battery() {
    let limits = |wait_on_battery| DeviceLimits {
        upload_kib_per_second: None,
        wait_on_battery,
        wait_on_metered: false,
    };
    let next = |from: Timestamp| Some(from + SignedDuration::from_hours(1));
    let now = at("10:00:00");
    let target = |pause, wait, battery| target(pause, limits(wait), battery, now, next);
    assert_eq!(target(None, false, false), Some(at("11:00:00")));
    assert_eq!(target(None, true, true), None);
    assert_eq!(target(None, false, true), Some(at("11:00:00")));
    let until = |time| Some(Some(at(time).as_millisecond()));
    assert_eq!(target(Some(None), false, false), None);
    assert_eq!(
        target(until("18:00:00"), false, false),
        Some(at("19:00:00"))
    );
    assert_eq!(
        target(until("09:00:00"), false, false),
        Some(at("11:00:00"))
    );
}

#[test]
fn the_alarm_rings_before_its_time_and_the_computer_is_held_around_it() {
    let mut waker = Waker::new(Fake::default());
    let due = Some(at("12:00:00"));
    waker.tick(at("10:00:00"), due, false);
    waker.tick(at("10:00:15"), due, false);
    assert_eq!(waker.machine.alarms, [Some(at("11:59:00"))]);
    assert_eq!(held(&waker), 0);
    waker.tick(at("11:59:01"), due, false);
    assert_eq!(held(&waker), 1);
    // The time has passed: the next one is armed, the hold goes on for a while.
    let tomorrow = Some(at("23:00:00"));
    waker.tick(at("12:00:05"), tomorrow, true);
    assert_eq!(held(&waker), 1);
    assert_eq!(waker.machine.alarms.last(), Some(&Some(at("22:59:00"))));
    waker.tick(at("12:03:10"), tomorrow, false);
    assert_eq!(held(&waker), 0);
    assert_eq!(waker.machine.suspended, 0, "the system sleeps by itself");
}

#[test]
fn switching_off_removes_the_alarm_once() {
    let mut waker = Waker::new(Fake::default());
    // Also what an earlier agent left behind.
    waker.tick(at("10:00:00"), None, false);
    waker.tick(at("10:00:15"), None, false);
    assert_eq!(waker.machine.alarms, [None]);
    waker.tick(at("10:00:30"), Some(at("12:00:00")), false);
    waker.tick(at("10:00:45"), None, false);
    assert_eq!(waker.machine.alarms, [None, Some(at("11:59:00")), None]);
}

#[test]
fn an_alarm_that_could_not_be_set_is_tried_again() {
    let mut waker = Waker::new(Fake {
        broken: true,
        ..Fake::default()
    });
    let due = Some(at("12:00:00"));
    waker.tick(at("10:00:00"), due, false);
    waker.machine.broken = false;
    waker.tick(at("10:00:15"), due, false);
    assert_eq!(waker.machine.alarms, [Some(at("11:59:00"))]);
}

/// Arms for 12:00 and lets the computer sleep until `woken`.
fn asleep(waker: &mut Waker<Fake>, woken: &str, busy: bool) {
    waker.tick(at("10:00:00"), Some(at("12:00:00")), false);
    waker.machine.slept = Some(Duration::from_secs(3600));
    waker.tick(at(woken), Some(at("12:00:00")), busy);
}

#[test]
fn a_computer_the_agent_woke_is_suspended_again_after_its_backup() {
    let mut waker = linux();
    asleep(&mut waker, "11:59:05", false);
    assert_eq!(waker.machine.unattended, [true]);
    let next = Some(at("23:00:00"));
    waker.tick(at("12:00:05"), next, true);
    waker.tick(at("12:10:00"), next, true);
    assert_eq!(waker.machine.suspended, 0, "it runs");
    waker.tick(at("12:20:00"), next, false);
    waker.tick(at("12:21:00"), next, false);
    assert_eq!(waker.machine.suspended, 0, "not at once");
    waker.tick(at("12:22:05"), next, false);
    assert_eq!(waker.machine.suspended, 1);
    assert_eq!(held(&waker), 0);
    waker.tick(at("12:40:00"), next, false);
    assert_eq!(waker.machine.suspended, 1, "once");
}

#[test]
fn a_computer_that_somebody_uses_or_woke_is_never_suspended() {
    // Somebody is signed in when it wakes, or later.
    let mut waker = linux();
    waker.machine.somebody = true;
    asleep(&mut waker, "11:59:05", false);
    waker.machine.somebody = false;
    waker.tick(at("12:30:00"), None, false);
    waker.tick(at("12:40:00"), None, false);
    assert_eq!(waker.machine.suspended, 0);

    let mut waker = linux();
    asleep(&mut waker, "11:59:05", false);
    waker.machine.somebody = true;
    waker.tick(at("12:05:00"), None, false);
    waker.machine.somebody = false;
    waker.tick(at("12:30:00"), None, false);
    assert_eq!(waker.machine.suspended, 0);

    // Woken at another time, or never asleep.
    for woken in ["11:00:00", "12:30:00"] {
        let mut waker = linux();
        asleep(&mut waker, woken, false);
        waker.tick(at("13:00:00"), None, false);
        waker.tick(at("13:10:00"), None, false);
        assert_eq!(waker.machine.suspended, 0, "{woken}");
    }
    let mut waker = linux();
    waker.tick(at("10:00:00"), Some(at("12:00:00")), false);
    waker.tick(at("11:59:05"), Some(at("12:00:00")), false);
    waker.tick(at("12:30:00"), None, false);
    waker.tick(at("12:40:00"), None, false);
    assert_eq!(waker.machine.suspended, 0);
}

#[test]
fn a_backup_that_only_waits_does_not_keep_the_computer_awake_for_ever() {
    let mut waker = linux();
    asleep(&mut waker, "11:59:05", true);
    for time in ["12:10:00", "12:29:00", "12:30:00", "12:33:00"] {
        waker.tick(at(time), None, true);
    }
    assert_eq!(waker.machine.suspended, 1);
}
