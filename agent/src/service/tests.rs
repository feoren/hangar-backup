use hangar_backup_protocol::agent::{CommandResult, DeviceLimits};
use hangar_backup_protocol::ease::{Drive, PauseRequest, PausedBy};
use hangar_backup_protocol::{
    BackupKind, Hooks, Job, JobSettings, Retention, RunState, Schedule, Trigger, VERSION,
};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};

use super::lookups::{bounded, MAX_LISTING};
use super::notes::programs_ran;
use super::pausing::minutes_to_morning;
use super::queue::ASK_GAP;
use super::state::{Shared, State, Task, HOOK_GAP, MAX_RUNS};
use super::timetable::held_note;
use crate::api::Api;
use crate::ask::Asked;
use crate::backup::Order;
use crate::connected::Connections;
use crate::pause::Book;
use crate::schedule::Clock;
use crate::status::{Board, Held, Outcome};
use crate::testutil::TempDir;
use crate::upkeep::Upkeep;
use crate::{running, update};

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
        measuring: Default::default(),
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
