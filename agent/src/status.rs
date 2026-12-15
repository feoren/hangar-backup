//! How the backups of this device stand, for the icon beside the clock. The icon is a program of its
//! own (`tray/`), because a service has no desktop; it reads the file this module writes. The file
//! holds no names of files.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use hangar_backup_protocol::{ChunkId, Job, RunState};
use serde::{Deserialize, Serialize};

use crate::access::write_private;

const FILE_NAME: &str = "status.json";
/// An agent that runs touches the file more often than this.
const ALIVE: Duration = Duration::from_secs(90);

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
    status: Status,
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

/// The agent's side: knows how the jobs stand and keeps the file current.
pub struct Board {
    path: PathBuf,
    stored: Stored,
    /// What the file holds; `None` when that is not known.
    written: Option<Vec<u8>>,
    /// The jobs whose backup is late.
    late: Vec<i64>,
    running: bool,
}

impl Board {
    /// What an earlier agent noted with the same access still holds, also while the server does not
    /// answer.
    pub fn load(dir: &Path, origin: &str) -> Self {
        let path = dir.join(FILE_NAME);
        let stored = load(&path).filter(|stored| stored.origin == origin);
        Self {
            stored: stored.unwrap_or_else(|| Stored {
                origin: origin.to_owned(),
                ..Stored::default()
            }),
            path,
            written: None,
            late: Vec::new(),
            running: false,
        }
    }

    pub fn set_jobs(&mut self, jobs: &[Job]) -> io::Result<()> {
        let enabled = jobs.iter().filter(|job| job.settings.enabled);
        self.stored.active = enabled.map(|job| (job.id, contents(job))).collect();
        let known = |id: &i64| jobs.iter().any(|job| job.id == *id);
        self.stored.jobs.retain(|id, _| known(id));
        self.save()
    }

    pub fn begin(&mut self, job: &Job) -> io::Result<()> {
        self.running = true;
        let last = self.stored.jobs.entry(job.id).or_insert_with(|| Last {
            result: None,
            of: String::new(),
            begun: true,
        });
        last.begun = true;
        self.save()
    }

    /// `None` when it has no result: it is tried again, or the agent ends.
    pub fn end(&mut self, job: &Job, result: Option<RunState>) -> io::Result<()> {
        self.running = false;
        if result.is_some() {
            let last = Last {
                result,
                of: contents(job),
                begun: false,
            };
            self.stored.jobs.insert(job.id, last);
        }
        self.save()
    }

    /// Called now and then, also without news: the file tells that the agent is alive.
    pub fn refresh(&mut self, late: Vec<i64>) -> io::Result<()> {
        self.late = late;
        // When this fails the file gets old, and the icon shows nothing instead of something wrong.
        self.save()?;
        // Only the time: nothing has to reach the disk for that.
        self.touch(SystemTime::now())
    }

    /// The agent ends: from now on nobody knows how things stand.
    pub fn leave(&self) -> io::Result<()> {
        self.touch(SystemTime::UNIX_EPOCH)
    }

    fn touch(&self, at: SystemTime) -> io::Result<()> {
        let file = fs::File::options().write(true).open(&self.path)?;
        file.set_modified(at)
    }

    /// Writes only what the file does not hold yet.
    fn save(&mut self) -> io::Result<()> {
        self.stored.status = self.status();
        let text = serde_json::to_vec(&self.stored)?;
        if self.written.as_ref() == Some(&text) && self.path.exists() {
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
    match load(&path) {
        Some(stored) if alive => stored.status,
        _ => Status::Idle,
    }
}

fn load(path: &Path) -> Option<Stored> {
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
                paths: vec!["/a".into()],
                excludes: Vec::new(),
                schedules: Vec::new(),
                retention: Retention::default(),
            },
        }
    }

    #[test]
    fn the_most_urgent_job_decides() {
        let dir = TempDir::new("status");
        let shown = || read(dir.path(), SystemTime::now());
        assert_eq!(shown(), Status::Idle, "no agent yet");
        let mut board = Board::load(dir.path(), "here");
        board.set_jobs(&[]).unwrap();
        assert_eq!(shown(), Status::Idle);
        board.set_jobs(&[job(1, true), job(2, true)]).unwrap();
        assert_eq!(shown(), Status::Missing);
        board.begin(&job(1, true)).unwrap();
        assert_eq!(shown(), Status::Running);
        board.end(&job(1, true), Some(RunState::Succeeded)).unwrap();
        assert_eq!(shown(), Status::Missing, "the other one has none yet");
        board.end(&job(2, true), Some(RunState::Succeeded)).unwrap();
        assert_eq!(shown(), Status::Saved);
        board.refresh(vec![2]).unwrap();
        assert_eq!(shown(), Status::Missing, "late");
        board.refresh(Vec::new()).unwrap();
        for (result, status) in [
            (RunState::Warnings, Status::Missing),
            (RunState::Cancelled, Status::Missing),
            (RunState::Failed, Status::Failed),
        ] {
            board.end(&job(1, true), Some(result)).unwrap();
            assert_eq!(shown(), status);
        }
        board.begin(&job(1, true)).unwrap();
        board.end(&job(1, true), None).unwrap();
        assert_eq!(shown(), Status::Failed, "as before");
        // What another access noted says nothing about the jobs of this one.
        let mut other = Board::load(dir.path(), "other");
        other.set_jobs(&[job(1, true)]).unwrap();
        assert_eq!(shown(), Status::Missing);
        board.written = None;
        board.refresh(Vec::new()).unwrap();
        // After another start, before the server answers.
        let mut board = Board::load(dir.path(), "here");
        board.leave().unwrap();
        assert_eq!(shown(), Status::Idle);
        board.refresh(Vec::new()).unwrap();
        assert_eq!(shown(), Status::Failed);
        board.set_jobs(&[job(1, true), job(2, true)]).unwrap();
        assert_eq!(shown(), Status::Failed);
        board.set_jobs(&[job(1, false), job(2, true)]).unwrap();
        assert_eq!(shown(), Status::Saved);
    }

    #[test]
    fn an_agent_that_is_gone_says_nothing() {
        let dir = TempDir::new("status-alive");
        let mut board = Board::load(dir.path(), "here");
        board.set_jobs(&[job(1, true)]).unwrap();
        board.end(&job(1, true), Some(RunState::Succeeded)).unwrap();
        let later = SystemTime::now() + ALIVE;
        assert_eq!(read(dir.path(), later), Status::Idle);
        let path = dir.path().join(FILE_NAME);
        board.leave().unwrap();
        assert_eq!(read(dir.path(), SystemTime::now()), Status::Idle);
        board.refresh(Vec::new()).unwrap();
        assert_eq!(read(dir.path(), SystemTime::now()), Status::Saved);
        fs::write(&path, b"{").unwrap();
        assert_eq!(read(dir.path(), SystemTime::now()), Status::Idle);
    }

    #[test]
    fn green_means_that_all_the_job_names_is_backed_up() {
        let dir = TempDir::new("status-green");
        let shown = || read(dir.path(), SystemTime::now());
        let mut board = Board::load(dir.path(), "here");
        let mut one = job(1, true);
        board.set_jobs(std::slice::from_ref(&one)).unwrap();
        board.end(&one, Some(RunState::Succeeded)).unwrap();
        one.settings.name = "Other".into();
        board.set_jobs(std::slice::from_ref(&one)).unwrap();
        assert_eq!(shown(), Status::Saved);
        one.settings.paths.push("/b".into());
        board.set_jobs(std::slice::from_ref(&one)).unwrap();
        assert_eq!(shown(), Status::Missing, "a new folder");
        board.end(&one, Some(RunState::Succeeded)).unwrap();
        assert_eq!(shown(), Status::Saved);
        // The agent ends in the middle of the next one.
        board.begin(&one).unwrap();
        let mut board = Board::load(dir.path(), "here");
        board.refresh(Vec::new()).unwrap();
        assert_eq!(shown(), Status::Missing);
    }

    #[test]
    fn what_could_not_be_written_is_written_later() {
        let dir = TempDir::new("status-unwritten");
        let shown = || read(dir.path(), SystemTime::now());
        let mut board = Board::load(dir.path(), "here");
        let one = job(1, true);
        board.set_jobs(std::slice::from_ref(&one)).unwrap();
        board.end(&one, Some(RunState::Succeeded)).unwrap();
        // A folder in the way of the file.
        let blocked = dir.path().join(format!("{FILE_NAME}.tmp"));
        fs::create_dir(&blocked).unwrap();
        board.end(&one, Some(RunState::Failed)).unwrap_err();
        board.refresh(Vec::new()).unwrap_err();
        fs::remove_dir(&blocked).unwrap();
        board.refresh(Vec::new()).unwrap();
        assert_eq!(shown(), Status::Failed);
    }
}
