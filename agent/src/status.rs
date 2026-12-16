//! How the backups of this device stand, for the icon beside the clock. The icon is a program of its
//! own (`tray/`), because a service has no desktop; it reads the small file this module writes, and
//! that says nothing but the state. What the state follows from stays in the agent's own folder.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use hangar_backup_protocol::{ChunkId, Job, RunState};
use serde::{Deserialize, Serialize};

use crate::access::write_private;
use crate::log::Trouble;

/// For the icon.
const FILE_NAME: &str = "status.json";
/// For the agent itself, after its next start.
const NOTES: &str = "board.json";
/// An agent that runs writes the file more often than this.
const ALIVE: Duration = Duration::from_secs(90);
/// How long the end of the agent waits for the last word to the icon.
const LAST_WORD: Duration = Duration::from_secs(2);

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
        })
    }

    pub fn set_jobs(&mut self, jobs: &[Job]) {
        let enabled = jobs.iter().filter(|job| job.settings.enabled);
        self.stored.active = enabled.map(|job| (job.id, contents(job))).collect();
        let known = |id: &i64| jobs.iter().any(|job| job.id == *id);
        self.stored.jobs.retain(|id, _| known(id));
        self.tell();
    }

    pub fn begin(&mut self, job: &Job) {
        self.running = true;
        let last = self.stored.jobs.entry(job.id).or_insert_with(|| Last {
            result: None,
            of: String::new(),
            begun: true,
        });
        last.begun = true;
        self.tell();
    }

    /// `None` when it has no result: it is tried again, or the agent ends.
    pub fn end(&mut self, job: &Job, result: Option<RunState>) {
        self.running = false;
        if result.is_some() {
            let last = Last {
                result,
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
        self.sign.show(Status::Idle);
        // If it takes longer, the file gets old and says the same.
        self.sign.wait(LAST_WORD);
    }

    fn tell(&mut self) {
        let saved = self.save();
        self.trouble.note(saved);
        self.sign.show(self.status());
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
    fn show(&self, status: Status) {
        let mut wanted = self.0.lock();
        wanted.status = status;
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
        loop {
            let nothing = |wanted: &mut Wanted| wanted.done == wanted.asked && !wanted.over;
            let waited = self.changed.wait_while(self.lock(), nothing);
            let wanted = waited.unwrap_or_else(PoisonError::into_inner);
            let (status, asked) = (wanted.status, wanted.asked);
            if wanted.done == asked {
                return;
            }
            // Nobody waits for the lock while the system writes.
            drop(wanted);
            trouble.note(put(path, public, status));
            self.lock().done = asked;
            self.changed.notify_all();
        }
    }
}

/// Always anew: the age of the file tells that the agent is alive. It need not survive a power cut.
fn put(path: &Path, public: bool, status: Status) -> io::Result<()> {
    let temporary = path.with_added_extension("tmp");
    let _ = fs::remove_file(&temporary);
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temporary)?;
    file.write_all(&serde_json::to_vec(&Shown { status })?)?;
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

/// Differs when a job backs up something else. A hash, because the paths are names.
fn contents(job: &Job) -> String {
    let named = (&job.settings.paths, &job.settings.excludes);
    let mut hash = ChunkId::of(format!("{named:?}").as_bytes()).to_string();
    hash.truncate(16);
    hash
}

/// The icon's side: what the agent of this folder says, `Idle` when it is not running.
pub fn read(dir: &Path, now: SystemTime) -> Status {
    let path = dir.join(FILE_NAME);
    let touched = fs::metadata(&path).and_then(|file| file.modified());
    // A time in the future is one of a clock that was put right.
    let alive = touched.is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age < ALIVE));
    match load::<Shown>(&path) {
        Some(shown) if alive => shown.status,
        _ => Status::Idle,
    }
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
            },
        }
    }

    fn board(dir: &TempDir, origin: &str) -> Board {
        Board::load(dir.path(), dir.path(), origin, false).unwrap()
    }

    /// What the icon shows once the last word of this board is written.
    fn shown(board: &Board) -> Status {
        assert!(board.sign.wait(Duration::from_secs(20)));
        read(board.path.parent().unwrap(), SystemTime::now())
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
        own.end(&job(1, true), Some(RunState::Succeeded));
        assert_eq!(shown(&own), Status::Missing, "the other one has none yet");
        own.end(&job(2, true), Some(RunState::Succeeded));
        assert_eq!(shown(&own), Status::Saved);
        own.refresh(vec![2]);
        assert_eq!(shown(&own), Status::Missing, "late");
        own.refresh(Vec::new());
        for (result, status) in [
            (RunState::Warnings, Status::Missing),
            (RunState::Cancelled, Status::Missing),
            (RunState::Failed, Status::Failed),
        ] {
            own.end(&job(1, true), Some(result));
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
        own.end(&job(1, true), Some(RunState::Succeeded));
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
        own.end(&one, Some(RunState::Succeeded));
        one.settings.name = "Other".into();
        own.set_jobs(std::slice::from_ref(&one));
        assert_eq!(shown(&own), Status::Saved);
        one.settings.paths.push("/b".into());
        own.set_jobs(std::slice::from_ref(&one));
        assert_eq!(shown(&own), Status::Missing, "a new folder");
        own.end(&one, Some(RunState::Succeeded));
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
            own.end(&one, Some(RunState::Succeeded));
            assert_eq!(shown(&own), Status::Saved);
            // A folder in the way of the file.
            let blocked = dir.path().join(format!("{name}.tmp"));
            fs::create_dir(&blocked).unwrap();
            own.end(&one, Some(RunState::Failed));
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

    /// As when a user makes the system hold back whoever writes the file.
    #[test]
    fn a_file_that_cannot_be_written_holds_up_nothing() {
        let sign = Sign(Arc::new(SignState::default()));
        sign.show(Status::Saved);
        assert!(!sign.wait(Duration::from_millis(50)));
        sign.show(Status::Failed);
        assert_eq!(sign.0.lock().status, Status::Failed);
    }
}
