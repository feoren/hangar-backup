//! The pause of this computer: no backup begins while it lasts, a running one is held, a restore
//! never waits. It comes with the config of the server or from somebody at the computer (the icon),
//! also without a connection, and is told later; the younger change counts, which the server
//! decides. The clocks of server and computer need not agree, so the end is kept by the clock of
//! the computer, and by one that nobody can set while the agent runs ([`Clock`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::DevicePause;
use hangar_backup_protocol::ease::{Pause, PauseRequest, PausedBy};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::access::write_private;
use crate::api::ApiError;
use crate::control::{Control, Halt};
use crate::log::Trouble;

const FILE_NAME: &str = "pause.json";
/// How often a held run looks whether the pause is over.
const LOOK: Duration = Duration::from_millis(500);

/// The end of the pause that lasts, by the clock of this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Lasting {
    /// `None` until somebody goes on.
    until_ms: Option<i64>,
    /// When this end was noted: a clock that was set back must not stretch the pause.
    noted_ms: i64,
    /// Made with the icon.
    here: bool,
}

/// A change at this computer that the server has not heard of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Change {
    pause: Option<PauseRequest>,
    at_ms: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    /// [`crate::Access::origin`].
    origin: String,
    /// The server knows of pauses; without that none can be made here.
    takes: bool,
    lasting: Option<Lasting>,
    unsent: Option<Change>,
}

pub(crate) struct Book {
    path: PathBuf,
    stored: Mutex<(Stored, Trouble)>,
    clock: Mutex<Clock>,
    /// Somebody waits for files: a held run gives way, because only one thing is done at a time.
    restore_waits: AtomicBool,
    /// Told when there is something to tell the server.
    pub changed: Notify,
}

fn wall_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// How long the computer runs, the time it slept included; only differences mean something.
#[cfg(unix)]
fn running_ms() -> i64 {
    use rustix::time::{clock_gettime, ClockId};
    // On macOS this one goes on during sleep, on Linux only the other.
    #[cfg(target_os = "linux")]
    let id = ClockId::Boottime;
    #[cfg(not(target_os = "linux"))]
    let id = ClockId::Monotonic;
    let time = clock_gettime(id);
    time.tv_sec * 1000 + time.tv_nsec / 1_000_000
}

/// `Instant` is the performance counter of Windows, which goes on during sleep.
#[cfg(windows)]
fn running_ms() -> i64 {
    static BEGUN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let begun = BEGUN.get_or_init(Instant::now);
    i64::try_from(begun.elapsed().as_millis()).unwrap_or(i64::MAX)
}

/// The time of day as it was at the beginning and what has passed since: when somebody sets the
/// clock of the computer, a pause gets neither shorter nor longer, and its age stays right.
#[derive(Debug, Clone, Copy)]
struct Clock {
    wall_ms: i64,
    running_ms: i64,
}

/// Two clocks never agree to the millisecond; a difference up to here is none.
const SAME_MS: i64 = 2000;

impl Clock {
    fn new() -> Self {
        Self {
            wall_ms: wall_ms(),
            running_ms: running_ms(),
        }
    }

    fn at(self, running_ms: i64) -> i64 {
        self.wall_ms + (running_ms - self.running_ms)
    }

    fn now(self) -> i64 {
        self.at(running_ms())
    }

    /// A time of this clock as the computer shows it at the moment.
    fn shown(self, time_ms: i64, wall_ms: i64, running_ms: i64) -> i64 {
        match wall_ms - self.at(running_ms) {
            set if set.abs() > SAME_MS => time_ms.saturating_add(set),
            _ => time_ms,
        }
    }
}

impl Book {
    pub fn load(dir: &Path, origin: &str) -> Self {
        let path = dir.join(FILE_NAME);
        let stored = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Stored>(&text).ok())
            .filter(|stored| stored.origin == origin)
            .unwrap_or_else(|| Stored {
                origin: origin.to_owned(),
                ..Stored::default()
            });
        Self {
            path,
            stored: Mutex::new((stored, Trouble::new("the pause cannot be noted"))),
            clock: Mutex::new(Clock::new()),
            restore_waits: AtomicBool::new(false),
            changed: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, (Stored, Trouble)> {
        self.stored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, held: &mut (Stored, Trouble)) {
        let saved = self.write(&held.0);
        held.1.note(saved);
    }

    fn write(&self, stored: &Stored) -> io::Result<()> {
        let temporary = self.path.with_added_extension("tmp");
        let _ = fs::remove_file(&temporary);
        write_private(&temporary, &serde_json::to_vec(stored)?)?;
        fs::rename(&temporary, &self.path)
    }

    fn clock(&self) -> MutexGuard<'_, Clock> {
        self.clock.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Before a change: with nothing kept by the old time, a clock that was set right counts.
    fn now_for_change(&self) -> i64 {
        let kept = {
            let held = self.lock();
            held.0.lasting.is_some() || held.0.unsent.is_some()
        };
        let mut clock = self.clock();
        if !kept {
            *clock = Clock::new();
        }
        clock.now()
    }

    pub fn set_restore_waits(&self, waits: bool) {
        self.restore_waits.store(waits, Ordering::Relaxed);
    }

    pub fn takes(&self) -> bool {
        self.lock().0.takes
    }

    pub fn paused(&self) -> bool {
        self.lasts().is_some()
    }

    /// Who made the pause that lasts.
    fn lasts(&self) -> Option<PausedBy> {
        let now = self.clock().now();
        self.until_at(now)?;
        let here = self.lock().0.lasting?.here;
        Some(match here {
            true => PausedBy::Device,
            false => PausedBy::Admin,
        })
    }

    /// `None` without a pause; `Some(None)` for one without an end. As the clock of the computer
    /// shows it.
    pub fn until(&self) -> Option<Option<i64>> {
        let clock = *self.clock();
        let until = self.until_at(clock.now())?;
        Some(until.map(|until| clock.shown(until, wall_ms(), running_ms())))
    }

    fn until_at(&self, now: i64) -> Option<Option<i64>> {
        let mut held = self.lock();
        let lasting = held.0.lasting.as_mut()?;
        if let Some(until) = lasting.until_ms {
            if now < lasting.noted_ms {
                lasting.until_ms = Some(now + (until - lasting.noted_ms));
                lasting.noted_ms = now;
            }
        }
        match lasting.until_ms {
            Some(until) if now >= until => None,
            until => Some(until),
        }
    }

    /// Takes over what the config of the server says. A change made here that the server has not
    /// heard of yet counts until it has.
    pub fn apply(&self, takes: bool, pause: Option<Pause>, server_now: Option<i64>) {
        self.apply_at(takes, pause, server_now, self.now_for_change());
    }

    fn apply_at(&self, takes: bool, pause: Option<Pause>, server_now: Option<i64>, now: i64) {
        let mut held = self.lock();
        let stored = &mut held.0;
        let before = (stored.takes, stored.lasting, stored.unsent);
        stored.takes = takes;
        if !takes {
            stored.lasting = None;
            stored.unsent = None;
        } else if stored.unsent.is_none() {
            stored.lasting = pause.map(|pause| Lasting {
                // Without the server's time the pause counts from its beginning, as if that were
                // now: it may last longer here, never shorter.
                until_ms: pause.until_ms.map(|until| {
                    let left = until.saturating_sub(server_now.unwrap_or(pause.since_ms));
                    now.saturating_add(left.max(0))
                }),
                noted_ms: now,
                here: pause.by == PausedBy::Device,
            });
        }
        if before != (stored.takes, stored.lasting, stored.unsent) {
            self.save(&mut held);
        }
    }

    /// Somebody at this computer pauses, or goes on with `None`. It counts at once. `false` when
    /// the server knows of no pauses.
    pub fn set_here(&self, pause: Option<PauseRequest>) -> bool {
        self.set_here_at(pause, self.now_for_change())
    }

    fn set_here_at(&self, pause: Option<PauseRequest>, now: i64) -> bool {
        let mut held = self.lock();
        if !held.0.takes {
            return false;
        }
        held.0.lasting = pause.map(|pause| Lasting {
            until_ms: pause
                .minutes
                .map(|minutes| now + i64::from(minutes) * 60_000),
            noted_ms: now,
            here: true,
        });
        held.0.unsent = Some(Change { pause, at_ms: now });
        self.save(&mut held);
        drop(held);
        self.changed.notify_one();
        true
    }

    /// What the server is still to hear, and the mark to give [`Book::sent`].
    pub fn unsent(&self) -> Option<(i64, DevicePause)> {
        let now = self.clock().now();
        self.unsent_at(now)
    }

    fn unsent_at(&self, now: i64) -> Option<(i64, DevicePause)> {
        let change = self.lock().0.unsent?;
        let ago = now.saturating_sub(change.at_ms).max(0) / 1000;
        let told = DevicePause {
            pause: change.pause,
            seconds_ago: ago.unsigned_abs(),
        };
        Some((change.at_ms, told))
    }

    /// The server has the change made at `at`; one made since still waits.
    pub fn sent(&self, at: i64) {
        let mut held = self.lock();
        if held.0.unsent.is_some_and(|change| change.at_ms == at) {
            held.0.unsent = None;
            self.save(&mut held);
        }
    }
}

/// Where one run waits while the computer is paused: between two parts of the backup.
pub(crate) struct Gate {
    book: Arc<Book>,
    /// All the waiting of the run together.
    limit: Duration,
    /// A job with a program before the backup has stopped something for it: that must not stay
    /// stopped for the length of a pause.
    never: bool,
    held: Mutex<Duration>,
    holding: AtomicBool,
    /// Whose pause ended the run. Kept from that moment: the pause may be over when somebody asks.
    ended_by: Mutex<Option<PausedBy>>,
}

impl Gate {
    pub fn new(book: Arc<Book>, limit: Duration, never: bool) -> Self {
        Self {
            book,
            limit,
            never,
            held: Mutex::new(Duration::ZERO),
            holding: AtomicBool::new(false),
            ended_by: Mutex::new(None),
        }
    }

    /// The run waits for the end of a pause just now.
    pub fn holding(&self) -> bool {
        self.holding.load(Ordering::Relaxed)
    }

    pub fn ended_by(&self) -> Option<PausedBy> {
        *self.ended_by.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self, by: PausedBy) -> ApiError {
        *self.ended_by.lock().unwrap_or_else(PoisonError::into_inner) = Some(by);
        ApiError::Halted(Halt::Paused)
    }

    /// Returns at once without a pause, and otherwise when it is over. [`Halt::Paused`] when the
    /// run has to end for it.
    pub async fn pass(&self, control: &Control) -> Result<(), ApiError> {
        let Some(by) = self.book.lasts() else {
            return Ok(());
        };
        if self.never {
            return Err(self.end(by));
        }
        let begun = Instant::now();
        let before = *self.held.lock().unwrap_or_else(PoisonError::into_inner);
        self.holding.store(true, Ordering::Relaxed);
        let ended = loop {
            let Some(by) = self.book.lasts() else {
                break Ok(());
            };
            // A restore is never held up, and it begins once this run is out of the way.
            if self.book.restore_waits.load(Ordering::Relaxed) {
                break Err(self.end(by));
            }
            let left = self.limit.saturating_sub(before + begun.elapsed());
            if left.is_zero() {
                break Err(self.end(by));
            }
            tokio::select! {
                () = tokio::time::sleep(left.min(LOOK)) => {}
                reason = control.wait() => break Err(ApiError::Halted(reason)),
            }
        };
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = before + begun.elapsed();
        self.holding.store(false, Ordering::Relaxed);
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    const HOUR: i64 = 3_600_000;

    fn request(minutes: Option<u32>) -> Option<PauseRequest> {
        Some(PauseRequest { minutes })
    }

    fn pause(since_ms: i64, until_ms: Option<i64>) -> Option<Pause> {
        Some(Pause {
            since_ms,
            until_ms,
            by: PausedBy::Admin,
        })
    }

    #[test]
    fn the_end_is_kept_by_the_clock_of_the_computer() {
        let dir = TempDir::new("pause-clocks");
        let book = Book::load(dir.path(), "here");
        // The server is a day ahead, and the pause began half an hour before the computer heard.
        let server = 100 * HOUR;
        let told = pause(server - HOUR / 2, Some(server + HOUR / 2));
        book.apply_at(true, told, Some(server), 10 * HOUR);
        assert_eq!(book.until_at(10 * HOUR), Some(Some(10 * HOUR + HOUR / 2)));
        assert_eq!(book.until_at(10 * HOUR + HOUR / 2), None);
        // Without the server's time it counts as if it began now.
        book.apply_at(true, told, None, 10 * HOUR);
        assert_eq!(book.until_at(10 * HOUR), Some(Some(11 * HOUR)));
        // A clock set back stretches nothing.
        assert_eq!(book.until_at(2 * HOUR), Some(Some(3 * HOUR)));
        assert_eq!(book.until_at(3 * HOUR), None);
        book.apply_at(true, pause(0, None), Some(HOUR), 10 * HOUR);
        assert_eq!(book.until_at(i64::MAX), Some(None));
        book.apply_at(true, None, None, 10 * HOUR);
        assert_eq!(book.until_at(10 * HOUR), None);
    }

    #[test]
    fn a_change_here_counts_until_the_server_has_it_and_outlives_the_agent() {
        let dir = TempDir::new("pause-here");
        let book = Book::load(dir.path(), "here");
        assert!(!book.set_here_at(request(None), 0), "an older server");
        book.apply_at(true, None, None, 0);
        assert!(book.set_here_at(request(Some(60)), HOUR));
        // What the server said before it heard of this changes nothing.
        book.apply_at(true, None, Some(HOUR), HOUR);
        let book = Book::load(dir.path(), "here");
        assert_eq!(book.until_at(HOUR), Some(Some(2 * HOUR)));
        assert!(book.lock().0.lasting.unwrap().here);
        let (at, told) = book.unsent_at(HOUR + 90_000).unwrap();
        assert_eq!((told.pause, told.seconds_ago), (request(Some(60)), 90));
        // A later change is not taken for told with the earlier one.
        assert!(book.set_here_at(None, HOUR + 100_000));
        book.sent(at);
        let (at, told) = book.unsent_at(HOUR + 100_000).unwrap();
        assert_eq!((told.pause, told.seconds_ago), (None, 0));
        book.sent(at);
        assert!(book.unsent().is_none());
        book.apply_at(true, pause(0, None), None, HOUR);
        assert_eq!(book.until_at(HOUR), Some(None));
        assert!(!book.lock().0.lasting.unwrap().here);
        // A server that knows of no pauses, after going back to an older one.
        book.apply_at(false, None, None, HOUR);
        assert_eq!(book.until_at(HOUR), None);
        // Another server's pause is none of this one.
        book.apply_at(true, pause(0, None), None, HOUR);
        assert_eq!(Book::load(dir.path(), "there").until_at(HOUR), None);
    }

    #[test]
    fn a_clock_that_is_set_changes_neither_the_pause_nor_its_age() {
        let clock = Clock {
            wall_ms: 10 * HOUR,
            running_ms: 5000,
        };
        // A minute later, whatever the computer shows by now.
        assert_eq!(clock.at(65_000), 10 * HOUR + 60_000);
        let end = 11 * HOUR;
        assert_eq!(clock.shown(end, 13 * HOUR + 60_000, 65_000), 14 * HOUR);
        assert_eq!(clock.shown(end, 9 * HOUR + 60_000, 65_000), 10 * HOUR);
        assert_eq!(clock.shown(end, 10 * HOUR + 60_900, 65_000), end);
    }

    #[test]
    fn what_is_kept_goes_on_by_the_clock_it_was_made_with() {
        let dir = TempDir::new("pause-set-clock");
        let book = Book::load(dir.path(), "here");
        book.apply(true, None, None);
        assert!(book.set_here(request(Some(60))));
        // As if the time of day had been three hours behind until now.
        book.clock().wall_ms -= 3 * HOUR;
        {
            let mut held = book.lock();
            let lasting = held.0.lasting.as_mut().unwrap();
            lasting.until_ms = lasting.until_ms.map(|until| until - 3 * HOUR);
            lasting.noted_ms -= 3 * HOUR;
            held.0.unsent.as_mut().unwrap().at_ms -= 3 * HOUR;
        }
        assert!(book.paused());
        assert!(book.unsent().unwrap().1.seconds_ago < 60);
        let left = book.until().unwrap().unwrap() - wall_ms();
        assert!((HOUR - 60_000..=HOUR + SAME_MS).contains(&left), "{left}");
        // With nothing kept the right time counts from then on.
        let (at, _) = book.unsent().unwrap();
        book.sent(at);
        book.apply(true, None, None);
        book.apply(true, None, None);
        assert!((book.clock().now() - wall_ms()).abs() < SAME_MS);
    }

    #[tokio::test]
    async fn a_held_run_gives_way_to_a_restore_and_says_whose_pause_it_was() {
        let dir = TempDir::new("pause-restore");
        let (book, gate) = gate(&dir, Duration::from_secs(60), false);
        let control = Control::idle();
        book.set_restore_waits(true);
        gate.pass(&control).await.unwrap();
        book.set_restore_waits(false);
        book.set_here(request(None));
        let restore = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(gate.holding());
            book.set_restore_waits(true);
        };
        let (passed, ()) = tokio::join!(gate.pass(&control), restore);
        assert!(matches!(passed, Err(ApiError::Halted(Halt::Paused))));
        book.set_here(None);
        assert_eq!(gate.ended_by(), Some(PausedBy::Device));
    }

    fn gate(dir: &TempDir, limit: Duration, never: bool) -> (Arc<Book>, Gate) {
        let book = Arc::new(Book::load(dir.path(), "here"));
        book.apply(true, None, None);
        (book.clone(), Gate::new(book, limit, never))
    }

    #[tokio::test]
    async fn a_run_waits_for_the_end_of_the_pause_and_a_cancel_gets_through() {
        let dir = TempDir::new("pause-gate");
        let (book, gate) = gate(&dir, Duration::from_secs(60), false);
        let control = Control::idle();
        gate.pass(&control).await.unwrap();
        book.set_here(request(None));
        let resume = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(gate.holding());
            book.set_here(None);
        };
        let (passed, ()) = tokio::join!(gate.pass(&control), resume);
        passed.unwrap();
        assert!(!gate.holding());
        book.set_here(request(None));
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            control.halt(Halt::Cancelled);
        };
        let (passed, ()) = tokio::join!(gate.pass(&control), cancel);
        assert!(matches!(passed, Err(ApiError::Halted(Halt::Cancelled))));
    }

    #[tokio::test]
    async fn the_waiting_of_a_run_counts_together_and_a_program_before_forbids_it() {
        let dir = TempDir::new("pause-limit");
        let (book, held) = gate(&dir, Duration::from_millis(800), false);
        let control = Control::idle();
        book.set_here(request(None));
        let resume = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            book.set_here(None);
        };
        let (passed, ()) = tokio::join!(held.pass(&control), resume);
        passed.unwrap();
        book.set_here(request(None));
        let begun = Instant::now();
        let passed = held.pass(&control).await;
        assert!(matches!(passed, Err(ApiError::Halted(Halt::Paused))));
        assert!(
            begun.elapsed() < Duration::from_millis(750),
            "the rest only"
        );
        let never = Gate::new(book.clone(), Duration::from_secs(60), true);
        let passed = never.pass(&control).await;
        assert!(matches!(passed, Err(ApiError::Halted(Halt::Paused))));
    }
}
