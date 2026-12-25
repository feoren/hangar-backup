//! How the backups of this device stand, for the icon beside the clock. The icon is a program of its
//! own (`tray/`), because a service has no desktop; it reads the small file this module writes, and
//! that says nothing but the state. Beside it lies the journal for the icon's window: the names of
//! the jobs and how their last backups ended, never a path or the name of a file. What the state
//! follows from stays in the agent's own folder.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use hangar_backup_protocol::{BackupKind, ChunkId, Job, RunState, RunStats, Schedule};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::access::write_private;
use crate::log::Trouble;

/// For the icon.
const FILE_NAME: &str = "status.json";
/// For the icon's window.
const JOURNAL: &str = "journal.json";
/// For the icon: where the web interface is.
const SERVER: &str = "server.json";
/// How many ended backups the journal keeps.
const KEPT: usize = 60;
/// For the agent itself, after its next start.
const NOTES: &str = "board.json";
/// No job is called overdue sooner, in seconds.
const OVERDUE_AT_LEAST: i64 = 5 * DAY;
const DAY: i64 = 24 * 60 * 60;
/// An agent that runs writes the file more often than this.
const ALIVE: Duration = Duration::from_secs(90);
/// How long the end of the agent waits for the last word to the icon.
pub(crate) const LAST_WORD: Duration = Duration::from_secs(2);

/// Why the schedule waits although a backup is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    Battery,
    Metered,
}

/// Whether the server answers the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// Not known: the agent has just started or woken, or is in another network than the server.
    #[default]
    Unknown,
    Answers,
    /// No answer for hours, see [`crate::timing::UNREACHABLE_AFTER`].
    Lost,
}

/// What the icon needs to open the web interface, and nothing else of the access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub address: String,
    pub device_id: i64,
}

/// What the icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Nothing to say: the agent does not run, or has no job.
    #[default]
    Idle,
    /// The last backup of every job is complete, and none is late.
    Saved,
    /// A job has no complete backup, or the time of one passed without it.
    Missing,
    /// The last backup of a job failed.
    Failed,
    /// A backup is running.
    Running,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stored {
    /// [`crate::Access::origin`].
    origin: String,
    /// The jobs whose state counts, not the disabled ones, with what each one backs up.
    active: BTreeMap<i64, String>,
    /// The last backup of each job.
    jobs: BTreeMap<i64, Last>,
    /// The name of every job, also of the disabled ones.
    #[serde(default)]
    names: BTreeMap<i64, String>,
    /// The last ended backups, the newest last.
    #[serde(default)]
    recent: VecDeque<Entry>,
    /// When the last backup of a job that left a snapshot ended.
    #[serde(default)]
    good: BTreeMap<i64, i64>,
    /// Since when each job that is switched on is known here.
    #[serde(default)]
    since: BTreeMap<i64, i64>,
    /// How old the last good backup of a job may get, see [`overdue_after`].
    #[serde(default)]
    overdue: BTreeMap<i64, i64>,
}

/// How a backup ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub state: RunState,
    pub kind: BackupKind,
    pub stats: RunStats,
}

/// One ended backup: counts and sizes, no path and no name of a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub job: i64,
    pub kind: BackupKind,
    pub state: RunState,
    /// Seconds since 1970, UTC.
    pub started: i64,
    pub ended: i64,
    pub files: u64,
    pub bytes_read: u64,
    pub bytes_uploaded: u64,
    pub files_skipped: u64,
}

/// What the icon's window shows. Every user of the computer may read it, as the state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub jobs: Vec<JobLine>,
    /// The newest last.
    pub runs: Vec<Entry>,
    /// The agent takes [`crate::ask_for_backup`]; one of an earlier version does not say so.
    #[serde(default)]
    pub can_start: bool,
    /// A backup is due and waits for this to end.
    #[serde(default)]
    pub held: Option<Held>,
    /// The agent takes [`crate::ask_for_pause`]: its server knows of pauses.
    #[serde(default)]
    pub can_pause: bool,
    /// The computer is paused.
    #[serde(default)]
    pub pause: Option<Paused>,
    /// Whether the server answers; an agent of an earlier version does not say.
    #[serde(default)]
    pub link: Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paused {
    /// Seconds since 1970 by the clock of this computer; `None` until somebody goes on.
    pub until: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobLine {
    pub id: i64,
    /// As the admin named it.
    pub name: String,
    /// Not disabled.
    pub active: bool,
    pub last: Option<RunState>,
    pub running: bool,
    /// Its next backup begins after what runs now.
    #[serde(default)]
    pub waiting: bool,
    /// When the last backup that left a snapshot ended, in seconds since 1970.
    #[serde(default)]
    pub good: Option<i64>,
    /// Since when it is switched on here; 0 when an earlier agent wrote the journal.
    #[serde(default)]
    pub since: i64,
    /// Seconds after which the last good backup is too old; `None` when age says nothing about
    /// this job: it is switched off or has no schedule.
    #[serde(default)]
    pub overdue_after: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Last {
    /// `None` until the first one has ended.
    result: Option<RunState>,
    /// What the job backed up then, see [`contents`].
    of: String,
    /// A later one has begun and not ended. Still set after the end of the agent in the middle.
    begun: bool,
}

/// What every user of the computer may know.
#[derive(Debug, Serialize, Deserialize)]
struct Shown {
    status: Status,
}

/// The agent's side: knows how the jobs stand and keeps the file current. What cannot be written
/// is written later; the backups go on meanwhile.
pub struct Board {
    path: PathBuf,
    stored: Stored,
    /// What the notes hold; `None` when that is not known.
    written: Option<Vec<u8>>,
    trouble: Trouble,
    sign: Sign,
    /// The jobs whose backup is late.
    late: Vec<i64>,
    running: bool,
    /// The job whose backup runs, and since when, in seconds since 1970.
    started: Option<(i64, i64)>,
    /// The jobs whose backup waits for its turn.
    waiting: Vec<i64>,
    /// The icon can ask for a backup.
    can_start: bool,
    held: Option<Held>,
    can_pause: bool,
    pause: Option<Paused>,
    link: Link,
}

impl Board {
    /// What an earlier agent noted in `dir` with the same access still holds, also while the server
    /// does not answer. The icon looks into `status_dir`.
    ///
    /// `public`: every user of the computer may read the file there.
    pub fn load(dir: &Path, status_dir: &Path, origin: &str, public: bool) -> io::Result<Self> {
        let path = dir.join(NOTES);
        let stored = load::<Stored>(&path).filter(|stored| stored.origin == origin);
        Ok(Self {
            stored: stored.unwrap_or_else(|| Stored {
                origin: origin.to_owned(),
                ..Stored::default()
            }),
            path,
            written: None,
            trouble: Trouble::new("the state of the backups cannot be noted"),
            sign: Sign::new(status_dir.join(FILE_NAME), public)?,
            late: Vec::new(),
            running: false,
            started: None,
            waiting: Vec::new(),
            can_start: false,
            held: None,
            can_pause: false,
            pause: None,
            link: Link::Unknown,
        })
    }

    /// From now on the icon can ask for a backup.
    pub fn set_can_start(&mut self) {
        self.can_start = true;
        self.tell();
    }

    pub fn set_waiting(&mut self, waiting: Vec<i64>) {
        if self.waiting != waiting {
            self.waiting = waiting;
            self.tell();
        }
    }

    pub fn set_held(&mut self, held: Option<Held>) {
        if self.held != held {
            self.held = held;
            self.tell();
        }
    }

    pub fn set_pause(&mut self, can_pause: bool, pause: Option<Paused>) {
        if (self.can_pause, self.pause) != (can_pause, pause) {
            (self.can_pause, self.pause) = (can_pause, pause);
            self.tell();
        }
    }

    pub fn set_link(&mut self, link: Link) {
        if self.link != link {
            self.link = link;
            self.tell();
        }
    }

    pub fn is_running(&self, job: i64) -> bool {
        self.running && self.started.is_some_and(|(id, _)| id == job)
    }

    pub fn set_jobs(&mut self, jobs: &[Job]) {
        let enabled = jobs.iter().filter(|job| job.settings.enabled);
        self.stored.active = enabled.map(|job| (job.id, contents(job))).collect();
        let known = |id: &i64| jobs.iter().any(|job| job.id == *id);
        self.stored.jobs.retain(|id, _| known(id));
        self.stored.recent.retain(|entry| known(&entry.job));
        self.stored.good.retain(|id, _| known(id));
        let limits = jobs.iter().filter(|job| job.settings.enabled);
        self.stored.overdue = limits
            .filter_map(|job| Some((job.id, overdue_after(&job.settings.schedules)?)))
            .collect();
        let active = &self.stored.active;
        self.stored.since.retain(|id, _| active.contains_key(id));
        for id in active.keys() {
            let now = Timestamp::now().as_second();
            self.stored.since.entry(*id).or_insert(now);
        }
        self.stored.names = jobs
            .iter()
            .map(|job| (job.id, job.settings.name.clone()))
            .collect();
        self.tell();
    }

    pub fn begin(&mut self, job: &Job) {
        self.running = true;
        self.started = Some((job.id, Timestamp::now().as_second()));
        self.waiting.retain(|id| *id != job.id);
        let last = self.stored.jobs.entry(job.id).or_insert_with(|| Last {
            result: None,
            of: String::new(),
            begun: true,
        });
        last.begun = true;
        self.tell();
    }

    /// `None` when it has no result: it is tried again, or the agent ends.
    pub fn end(&mut self, job: &Job, outcome: Option<Outcome>) {
        self.running = false;
        let started = self.started.take().filter(|(id, _)| *id == job.id);
        if let Some(outcome) = outcome {
            let ended = Timestamp::now().as_second();
            let stats = &outcome.stats;
            self.stored.recent.push_back(Entry {
                job: job.id,
                kind: outcome.kind,
                state: outcome.state,
                started: started.map_or(ended, |(_, at)| at),
                ended,
                files: stats.files,
                bytes_read: stats.bytes_read,
                bytes_uploaded: stats.bytes_uploaded,
                files_skipped: stats.files_skipped,
            });
            if outcome.state.has_snapshot() {
                self.stored.good.insert(job.id, ended);
            }
            while self.stored.recent.len() > KEPT {
                self.stored.recent.pop_front();
            }
            let last = Last {
                result: Some(outcome.state),
                of: contents(job),
                begun: false,
            };
            self.stored.jobs.insert(job.id, last);
        }
        self.tell();
    }

    /// Called now and then, also without news: the file tells that the agent is alive.
    pub fn refresh(&mut self, late: Vec<i64>) {
        self.late = late;
        self.tell();
    }

    /// The agent ends: from now on nobody knows how things stand.
    pub fn leave(&self) {
        let journal = Journal {
            held: None,
            link: Link::Unknown,
            ..self.journal(false)
        };
        self.sign.show(Status::Idle, journal);
        // If it takes longer, the file gets old and says the same.
        self.sign.wait(LAST_WORD);
    }

    fn tell(&mut self) {
        let saved = self.save();
        self.trouble.note(saved);
        self.sign.show(self.status(), self.journal(self.running));
    }

    fn journal(&self, running: bool) -> Journal {
        let running = self.started.filter(|_| running).map(|(id, _)| id);
        let jobs = self.stored.names.iter().map(|(id, name)| JobLine {
            id: *id,
            name: name.clone(),
            active: self.stored.active.contains_key(id),
            last: self.stored.jobs.get(id).and_then(|last| last.result),
            running: running == Some(*id),
            waiting: self.waiting.contains(id),
            good: self.stored.good.get(id).copied(),
            since: self.stored.since.get(id).copied().unwrap_or(0),
            overdue_after: self.stored.overdue.get(id).copied(),
        });
        Journal {
            can_start: self.can_start,
            held: self.held,
            can_pause: self.can_start && self.can_pause,
            pause: self.pause,
            link: self.link,
            jobs: jobs.collect(),
            runs: self.stored.recent.iter().cloned().collect(),
        }
    }

    /// Writes only what the file does not hold yet.
    fn save(&mut self) -> io::Result<()> {
        let text = serde_json::to_vec(&self.stored)?;
        if self.written.as_ref() == Some(&text) {
            return Ok(());
        }
        self.written = None;
        let temporary = self.path.with_added_extension("tmp");
        let _ = fs::remove_file(&temporary);
        write_private(&temporary, &text)?;
        fs::rename(&temporary, &self.path)?;
        self.written = Some(text);
        Ok(())
    }

    /// The most urgent state of all jobs; a running backup comes first.
    fn status(&self) -> Status {
        let of = |(id, contents): (&i64, &String)| match self.stored.jobs.get(id) {
            Some(last) if last.result == Some(RunState::Failed) => Status::Failed,
            Some(last)
                if last.result == Some(RunState::Succeeded)
                    && last.of == *contents
                    && !last.begun
                    && !self.late.contains(id) =>
            {
                Status::Saved
            }
            // Never backed up, or not all that the job names now, with gaps, cancelled, cut off or
            // late.
            _ => Status::Missing,
        };
        if self.running {
            return Status::Running;
        }
        let states: Vec<Status> = self.stored.active.iter().map(of).collect();
        [Status::Failed, Status::Missing, Status::Saved]
            .into_iter()
            .find(|state| states.contains(state))
            .unwrap_or(Status::Idle)
    }
}

/// Writes the file for the icon on a thread of its own. Whoever may read a file on Windows can make
/// the system hold back everybody who wants to write it, for as long as he likes: that must stop
/// nothing but the icon.
struct Sign(Arc<SignState>);

#[derive(Default)]
struct SignState {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

#[derive(Default)]
struct Wanted {
    status: Status,
    journal: Journal,
    /// Counts what was asked for, and up to where it is done, with success or without.
    asked: u64,
    done: u64,
    over: bool,
}

impl Sign {
    fn new(path: PathBuf, public: bool) -> io::Result<Self> {
        let state = Arc::new(SignState::default());
        let own = state.clone();
        std::thread::Builder::new()
            .name("status".into())
            .spawn(move || own.keep(&path, public))?;
        Ok(Self(state))
    }

    /// Only the newest one counts.
    fn show(&self, status: Status, journal: Journal) {
        let mut wanted = self.0.lock();
        wanted.status = status;
        wanted.journal = journal;
        wanted.asked += 1;
        self.0.changed.notify_all();
    }

    /// Until everything asked for is done; `false` when that takes too long.
    fn wait(&self, limit: Duration) -> bool {
        let open = |wanted: &mut Wanted| wanted.done < wanted.asked;
        let waited = self
            .0
            .changed
            .wait_timeout_while(self.0.lock(), limit, open);
        let waited = waited.unwrap_or_else(PoisonError::into_inner);
        !waited.1.timed_out()
    }
}

impl Drop for Sign {
    fn drop(&mut self) {
        self.0.lock().over = true;
        self.0.changed.notify_all();
    }
}

impl SignState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, path: &Path, public: bool) {
        let mut trouble = Trouble::new("the status cannot be shown");
        let journal_path = path.with_file_name(JOURNAL);
        // What the journal holds; written again only when that changes.
        let mut journal_written: Option<Vec<u8>> = None;
        loop {
            let nothing = |wanted: &mut Wanted| wanted.done == wanted.asked && !wanted.over;
            let waited = self.changed.wait_while(self.lock(), nothing);
            let wanted = waited.unwrap_or_else(PoisonError::into_inner);
            let (status, asked) = (wanted.status, wanted.asked);
            if wanted.done == asked {
                return;
            }
            let journal = serde_json::to_vec(&wanted.journal);
            // Nobody waits for the lock while the system writes.
            drop(wanted);
            let shown = serde_json::to_vec(&Shown { status });
            let written = shown
                .map_err(io::Error::from)
                .and_then(|shown| put(path, public, &shown));
            let journal = journal.map_err(io::Error::from).and_then(|journal| {
                if journal_written.as_ref() != Some(&journal) {
                    journal_written = None;
                    put(&journal_path, public, &journal)?;
                    journal_written = Some(journal);
                }
                Ok(())
            });
            trouble.note(written.and(journal));
            self.lock().done = asked;
            self.changed.notify_all();
        }
    }
}

/// Always anew: the age of the file tells that the agent is alive. Neither file needs to survive a
/// power cut: the journal comes from `board.json`, which is synced, and is written anew at the start.
fn put(path: &Path, public: bool, text: &[u8]) -> io::Result<()> {
    let temporary = path.with_added_extension("tmp");
    let _ = fs::remove_file(&temporary);
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(text)?;
    // On Windows the folder has the rules.
    #[cfg(unix)]
    if public {
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
    }
    #[cfg(not(unix))]
    let _ = public;
    drop(file);
    fs::rename(&temporary, path)
}

/// How old the last good backup of a job with these schedules may get before somebody should hear
/// of it: the longest time between two of its times and a day, and at least five days. The times of
/// a week repeat, and a change of the clocks is well within the day.
fn overdue_after(schedules: &[Schedule]) -> Option<i64> {
    const WEEK: i64 = 7 * DAY;
    let times: BTreeSet<i64> = schedules
        .iter()
        .flat_map(|schedule| {
            let minute = i64::from(schedule.minute) * 60;
            let days = schedule.weekdays.iter();
            days.map(move |day| i64::from(*day) * DAY + minute)
        })
        .collect();
    let mut before = times.last()? - WEEK;
    let mut longest = 0;
    for time in times {
        longest = longest.max(time - before);
        before = time;
    }
    Some(OVERDUE_AT_LEAST.max(longest + DAY))
}

/// Differs when a job backs up something else. A hash, because the paths are names.
fn contents(job: &Job) -> String {
    let named = (&job.settings.paths, &job.settings.excludes);
    let mut hash = ChunkId::of(format!("{named:?}").as_bytes()).to_string();
    hash.truncate(16);
    hash
}

/// Tells the icon where the web interface is, in a file every user may read with `public`.
pub fn write_server(dir: &Path, public: bool, server: &Server) -> io::Result<()> {
    put(&dir.join(SERVER), public, &serde_json::to_vec(server)?)
}

/// The icon's side of [`write_server`].
pub fn read_server(dir: &Path) -> Option<Server> {
    load(&dir.join(SERVER))
}

/// The icon's side: what the agent of this folder says, `Idle` when it is not running.
pub fn read(dir: &Path, now: SystemTime) -> Status {
    match load::<Shown>(&dir.join(FILE_NAME)) {
        Some(shown) if alive(dir, now) => shown.status,
        _ => Status::Idle,
    }
}

/// The icon's side: whether the agent of this folder has written its state lately. `Idle` alone
/// does not tell, an agent without a job says it too.
pub fn alive(dir: &Path, now: SystemTime) -> bool {
    let touched = fs::metadata(dir.join(FILE_NAME)).and_then(|file| file.modified());
    // A time in the future is one of a clock that was put right.
    touched.is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age < ALIVE))
}

/// After the agent is uninstalled, for an icon that still runs: no agent is expected any more.
pub(crate) fn forget(dir: &Path) {
    for name in [FILE_NAME, JOURNAL, SERVER] {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// The icon's side: the journal of the agent of this folder, also when it does not run.
pub fn read_journal(dir: &Path) -> Option<Journal> {
    load(&dir.join(JOURNAL))
}

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::{JobSettings, Retention};

    use super::*;
    use crate::testutil::TempDir;

    fn job(id: i64, enabled: bool) -> Job {
        Job {
            id,
            device_id: 1,
            settings: JobSettings {
                name: "Test".into(),
                enabled,
                method: Default::default(),
                paths: vec!["/a".into()],
                excludes: Vec::new(),
                schedules: Vec::new(),
                retention: Retention::default(),
                image: None,
                hooks: None,
                on_connect: None,
            },
        }
    }

    fn done(state: RunState) -> Option<Outcome> {
        let stats = RunStats {
            files: 3,
            bytes_uploaded: 7,
            ..RunStats::default()
        };
        Some(Outcome {
            state,
            kind: BackupKind::Full,
            stats,
        })
    }

    fn board(dir: &TempDir, origin: &str) -> Board {
        Board::load(dir.path(), dir.path(), origin, false).unwrap()
    }

    /// What the icon shows once the last word of this board is written.
    fn shown(board: &Board) -> Status {
        assert!(board.sign.wait(Duration::from_secs(20)));
        read(board.path.parent().unwrap(), SystemTime::now())
    }

    /// An agent that has ended holds nothing back.
    #[test]
    fn the_last_word_names_no_reason_to_wait() {
        let dir = TempDir::new("status-leave");
        let mut own = board(&dir, "here");
        own.set_jobs(&[job(1, true)]);
        own.set_held(Some(Held::Battery));
        own.leave();
        assert_eq!(read_journal(dir.path()).unwrap().held, None);
    }

    #[test]
    fn the_most_urgent_job_decides() {
        let dir = TempDir::new("status");
        assert_eq!(read(dir.path(), SystemTime::now()), Status::Idle);
        let mut own = board(&dir, "here");
        own.set_jobs(&[]);
        assert_eq!(shown(&own), Status::Idle);
        own.set_jobs(&[job(1, true), job(2, true)]);
        assert_eq!(shown(&own), Status::Missing);
        own.begin(&job(1, true));
        assert_eq!(shown(&own), Status::Running);
        own.end(&job(1, true), done(RunState::Succeeded));
        assert_eq!(shown(&own), Status::Missing, "the other one has none yet");
        own.end(&job(2, true), done(RunState::Succeeded));
        assert_eq!(shown(&own), Status::Saved);
        own.refresh(vec![2]);
        assert_eq!(shown(&own), Status::Missing, "late");
        own.refresh(Vec::new());
        for (result, status) in [
            (RunState::Warnings, Status::Missing),
            (RunState::Cancelled, Status::Missing),
            (RunState::Failed, Status::Failed),
        ] {
            own.end(&job(1, true), done(result));
            assert_eq!(shown(&own), status);
        }
        own.begin(&job(1, true));
        own.end(&job(1, true), None);
        assert_eq!(shown(&own), Status::Failed, "as before");
        own.leave();
        assert_eq!(shown(&own), Status::Idle);
        // After another start, before the server answers.
        let mut own = board(&dir, "here");
        own.refresh(Vec::new());
        assert_eq!(shown(&own), Status::Failed);
        own.set_jobs(&[job(1, true), job(2, true)]);
        assert_eq!(shown(&own), Status::Failed);
        own.set_jobs(&[job(1, false), job(2, true)]);
        assert_eq!(shown(&own), Status::Saved);
        // What another access noted says nothing about the jobs of this one.
        let mut other = board(&dir, "other");
        other.set_jobs(&[job(2, true)]);
        assert_eq!(shown(&other), Status::Missing);
    }

    #[test]
    fn an_agent_that_is_gone_says_nothing() {
        let dir = TempDir::new("status-alive");
        let mut own = board(&dir, "here");
        own.set_jobs(&[job(1, true)]);
        own.end(&job(1, true), done(RunState::Succeeded));
        assert_eq!(shown(&own), Status::Saved);
        let later = SystemTime::now() + ALIVE;
        assert_eq!(read(dir.path(), later), Status::Idle);
        own.leave();
        assert_eq!(read(dir.path(), SystemTime::now()), Status::Idle);
        own.refresh(Vec::new());
        assert_eq!(shown(&own), Status::Saved);
        fs::write(dir.path().join(FILE_NAME), b"{").unwrap();
        assert_eq!(shown(&own), Status::Idle);
    }

    #[test]
    fn green_means_that_all_the_job_names_is_backed_up() {
        let dir = TempDir::new("status-green");
        let mut own = board(&dir, "here");
        let mut one = job(1, true);
        own.set_jobs(std::slice::from_ref(&one));
        own.end(&one, done(RunState::Succeeded));
        one.settings.name = "Other".into();
        own.set_jobs(std::slice::from_ref(&one));
        assert_eq!(shown(&own), Status::Saved);
        one.settings.paths.push("/b".into());
        own.set_jobs(std::slice::from_ref(&one));
        assert_eq!(shown(&own), Status::Missing, "a new folder");
        own.end(&one, done(RunState::Succeeded));
        assert_eq!(shown(&own), Status::Saved);
        // The agent ends in the middle of the next one.
        own.begin(&one);
        assert_eq!(shown(&own), Status::Running);
        let mut own = board(&dir, "here");
        own.refresh(Vec::new());
        assert_eq!(shown(&own), Status::Missing);
    }

    #[test]
    fn what_could_not_be_written_is_written_later() {
        let dir = TempDir::new("status-unwritten");
        let one = job(1, true);
        for name in [FILE_NAME, NOTES] {
            let mut own = board(&dir, "here");
            own.set_jobs(std::slice::from_ref(&one));
            own.end(&one, done(RunState::Succeeded));
            assert_eq!(shown(&own), Status::Saved);
            // A folder in the way of the file.
            let blocked = dir.path().join(format!("{name}.tmp"));
            fs::create_dir(&blocked).unwrap();
            own.end(&one, done(RunState::Failed));
            let expected = match name {
                FILE_NAME => Status::Saved,
                _ => Status::Failed,
            };
            assert_eq!(shown(&own), expected, "{name}");
            fs::remove_dir(&blocked).unwrap();
            own.refresh(Vec::new());
            assert_eq!(shown(&own), Status::Failed);
            let mut own = board(&dir, "here");
            own.refresh(Vec::new());
            assert_eq!(shown(&own), Status::Failed);
        }
    }

    /// The file for everybody says nothing about what is backed up.
    #[test]
    fn the_file_holds_only_the_state() {
        let dir = TempDir::new("status-public");
        let mut own = board(&dir, "here");
        own.set_jobs(&[job(1, true)]);
        assert_eq!(shown(&own), Status::Missing);
        let text = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(text, r#"{"status":"missing"}"#);
    }

    /// Names of jobs and sizes, never a path; it outlives the agent.
    #[test]
    fn the_journal_tells_how_the_last_backups_ended() {
        let dir = TempDir::new("status-journal");
        assert_eq!(read_journal(dir.path()), None);
        let mut own = board(&dir, "here");
        let (one, two) = (job(1, true), job(2, false));
        own.set_jobs(&[one.clone(), two.clone()]);
        own.begin(&one);
        shown(&own);
        let journal = read_journal(dir.path()).unwrap();
        assert_eq!(journal.jobs.len(), 2);
        assert!(journal.jobs[0].running && journal.jobs[0].active);
        assert!(!journal.jobs[1].running && !journal.jobs[1].active);
        own.end(&one, done(RunState::Warnings));
        own.end(&two, done(RunState::Failed));
        own.end(&one, None);
        shown(&own);
        let journal = read_journal(dir.path()).unwrap();
        assert!(journal.jobs.iter().all(|line| !line.running));
        assert_eq!(journal.jobs[0].last, Some(RunState::Warnings));
        let runs: Vec<_> = journal
            .runs
            .iter()
            .map(|run| (run.job, run.state))
            .collect();
        assert_eq!(runs, [(1, RunState::Warnings), (2, RunState::Failed)]);
        let run = &journal.runs[0];
        assert_eq!(
            (run.files, run.bytes_uploaded, run.kind),
            (3, 7, BackupKind::Full)
        );
        assert!(run.started <= run.ended);
        let text = fs::read_to_string(dir.path().join(JOURNAL)).unwrap();
        assert!(text.contains("Test") && !text.contains("/a"), "{text}");
        // Only so many, and only of the jobs there are.
        for _ in 0..KEPT - 1 {
            own.end(&one, done(RunState::Succeeded));
        }
        own.set_jobs(std::slice::from_ref(&one));
        own.leave();
        let journal = read_journal(dir.path()).unwrap();
        assert_eq!(
            journal.runs.len(),
            KEPT - 1,
            "the oldest and the other job's are gone"
        );
        assert!(journal.runs.iter().all(|run| run.job == 1));
        let mut again = board(&dir, "here");
        again.refresh(Vec::new());
        shown(&again);
        assert_eq!(read_journal(dir.path()).unwrap().runs.len(), KEPT - 1);
    }

    #[test]
    fn the_journal_says_when_a_job_was_last_good_and_why_it_waits() {
        let dir = TempDir::new("status-good");
        let mut own = board(&dir, "here");
        let one = job(1, true);
        own.set_jobs(std::slice::from_ref(&one));
        own.set_held(Some(Held::Battery));
        shown(&own);
        let journal = read_journal(dir.path()).unwrap();
        assert_eq!(journal.held, Some(Held::Battery));
        assert!(journal.jobs[0].since > 0 && journal.jobs[0].good.is_none());
        own.end(&one, done(RunState::Warnings));
        own.end(&one, done(RunState::Failed));
        own.set_held(None);
        shown(&own);
        let journal = read_journal(dir.path()).unwrap();
        assert_eq!(journal.held, None);
        assert!(
            journal.jobs[0].good.is_some(),
            "a failure takes nothing back"
        );
        own.set_jobs(&[job(1, false)]);
        shown(&own);
        assert_eq!(read_journal(dir.path()).unwrap().jobs[0].since, 0);
    }

    #[test]
    fn how_old_a_backup_may_get_follows_the_schedule() {
        let at = |weekdays: &[u8], hour: u16| Schedule {
            kind: BackupKind::Incremental,
            weekdays: weekdays.to_vec(),
            minute: hour * 60,
        };
        let daily = at(&[0, 1, 2, 3, 4, 5, 6], 2);
        assert_eq!(overdue_after(std::slice::from_ref(&daily)), Some(5 * DAY));
        // Once a week: a week and a day.
        assert_eq!(overdue_after(&[at(&[3], 2)]), Some(8 * DAY));
        // Monday and Tuesday: from Tuesday it is six days to the next one.
        assert_eq!(overdue_after(&[at(&[0, 1], 2)]), Some(7 * DAY));
        // Two schedules fill each other's gaps.
        assert_eq!(overdue_after(&[at(&[0], 2), at(&[3], 2)]), Some(5 * DAY));
        assert_eq!(overdue_after(&[at(&[0], 2), daily]), Some(5 * DAY));
        assert_eq!(overdue_after(&[]), None);
    }

    #[test]
    fn a_job_without_a_schedule_or_switched_off_has_no_age_limit() {
        let dir = TempDir::new("status-overdue");
        let mut own = board(&dir, "here");
        let weekly = |id, enabled| {
            let mut job = job(id, enabled);
            job.settings.schedules = vec![Schedule {
                kind: BackupKind::Full,
                weekdays: vec![6],
                minute: 0,
            }];
            job
        };
        own.set_jobs(&[weekly(1, true), weekly(2, false), job(3, true)]);
        shown(&own);
        let journal = read_journal(dir.path()).unwrap();
        let limits: Vec<_> = journal.jobs.iter().map(|job| job.overdue_after).collect();
        assert_eq!(limits, [Some(8 * DAY), None, None]);
    }

    /// The address and the number of the device, and nothing else of the access.
    #[test]
    fn the_icon_is_told_where_the_web_interface_is() {
        let dir = TempDir::new("status-server");
        assert_eq!(read_server(dir.path()), None);
        let server = Server {
            address: "https://nas.local:8480".into(),
            device_id: 7,
        };
        write_server(dir.path(), false, &server).unwrap();
        assert_eq!(read_server(dir.path()), Some(server));
        let text = fs::read_to_string(dir.path().join(SERVER)).unwrap();
        assert_eq!(
            text,
            r#"{"address":"https://nas.local:8480","device_id":7}"#
        );
    }

    /// As when a user makes the system hold back whoever writes the file.
    #[test]
    fn a_file_that_cannot_be_written_holds_up_nothing() {
        let sign = Sign(Arc::new(SignState::default()));
        sign.show(Status::Saved, Journal::default());
        assert!(!sign.wait(Duration::from_millis(50)));
        sign.show(Status::Failed, Journal::default());
        assert_eq!(sign.0.lock().status, Status::Failed);
    }
}
