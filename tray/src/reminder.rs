//! When the icon reminds on the desktop (ADR 0006): a job had no good backup for longer than its
//! schedule allows (the agent says how long), or its last one failed. Each trouble is told once,
//! and at most once a day anything at all.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use hangar_backup_agent::{Journal, Status};
use hangar_backup_protocol::RunState;
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "reminder.json";
const DAY: i64 = 24 * 60 * 60;
/// After a notice that could not be shown, before the next try.
const RETRY: i64 = 10 * 60;

/// What was told, kept in the user's folder so a new start does not tell it again.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    /// When the last reminder was shown, in seconds since 1970.
    shown: i64,
    /// The jobs whose present trouble was told.
    told: BTreeSet<i64>,
    /// When showing a notice last failed; not kept, a new start tries at once.
    #[serde(skip)]
    failed_at: Option<i64>,
}

impl Memory {
    /// An unreadable note is an empty one.
    pub fn load(dir: &Path) -> Self {
        let text = fs::read(dir.join(FILE_NAME)).ok();
        text.and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let temporary = dir.join(format!("{FILE_NAME}.tmp"));
        fs::write(&temporary, serde_json::to_vec(self)?)?;
        fs::rename(&temporary, dir.join(FILE_NAME))
    }
}

/// The names of the jobs to tell about, as the admin named them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reminder {
    pub failed: Vec<String>,
    pub overdue: Vec<String>,
}

/// What to tell now, if anything; `memory` follows.
pub fn look(journal: &Journal, now: i64, memory: &mut Memory) -> Option<Reminder> {
    let mut reminder = Reminder::default();
    let mut news = Vec::new();
    memory
        .told
        .retain(|id| journal.jobs.iter().any(|job| job.id == *id && job.active));
    for job in journal.jobs.iter().filter(|job| job.active) {
        // Since the last good one; for a job without one, since it is switched on here. An agent of
        // an earlier version says neither.
        let since = job.good.unwrap_or(job.since);
        let failed = job.last == Some(RunState::Failed);
        let overdue = job
            .overdue_after
            .is_some_and(|limit| since != 0 && now - since >= limit);
        if !failed && !overdue {
            memory.told.remove(&job.id);
        } else if !job.running && !job.waiting && !memory.told.contains(&job.id) {
            news.push(job.id);
            match failed {
                true => reminder.failed.push(job.name.clone()),
                false => reminder.overdue.push(job.name.clone()),
            }
        }
    }
    // A clock that was set back must not silence it for longer.
    let today = memory.shown <= now && now - memory.shown < DAY;
    if news.is_empty() || today {
        return None;
    }
    memory.shown = now;
    memory.told.extend(news);
    Some(reminder)
}

/// Shows what is due through `show`. Only what was shown counts as told. `true` when `memory` holds
/// something new to keep.
pub fn remind(
    journal: &Journal,
    now: i64,
    memory: &mut Memory,
    show: impl FnOnce(&Reminder) -> io::Result<()>,
) -> io::Result<bool> {
    let pause = |failed: i64| failed <= now && now - failed < RETRY;
    if memory.failed_at.is_some_and(pause) {
        return Ok(false);
    }
    let before = memory.clone();
    if let Some(due) = look(journal, now, memory) {
        if let Err(error) = show(&due) {
            *memory = before;
            memory.failed_at = Some(now);
            return Err(error);
        }
        memory.failed_at = None;
    }
    Ok(*memory != before)
}

/// Nothing is said while a backup runs: it may just be the one that was missing.
pub fn may_speak(status: Status) -> bool {
    status != Status::Running
}

#[cfg(test)]
mod tests {
    use hangar_backup_agent::JobLine;

    use super::*;

    const NOW: i64 = 100 * DAY;

    fn job(id: i64, last: Option<RunState>, good: Option<i64>) -> JobLine {
        JobLine {
            id,
            name: format!("job {id}"),
            active: true,
            last,
            running: false,
            waiting: false,
            good,
            since: NOW - 30 * DAY,
            overdue_after: Some(5 * DAY),
        }
    }

    fn journal(jobs: Vec<JobLine>) -> Journal {
        Journal {
            jobs,
            ..Journal::default()
        }
    }

    #[test]
    fn each_trouble_is_told_once_and_at_most_once_a_day() {
        let good = Some(RunState::Succeeded);
        let mut memory = Memory::default();
        let fine = journal(vec![job(1, good, Some(NOW - 4 * DAY))]);
        assert_eq!(look(&fine, NOW, &mut memory), None);
        let both = journal(vec![
            job(1, good, Some(NOW - 5 * DAY)),
            job(2, Some(RunState::Failed), Some(NOW)),
        ]);
        let told = look(&both, NOW, &mut memory).unwrap();
        assert_eq!(told.overdue, ["job 1"]);
        assert_eq!(told.failed, ["job 2"]);
        assert_eq!(look(&both, NOW + 3 * DAY, &mut memory), None, "told");
        // Another trouble waits until a day has passed.
        let third = journal(vec![job(1, good, Some(NOW - 5 * DAY)), job(3, None, None)]);
        assert_eq!(look(&third, NOW + DAY - 1, &mut memory), None);
        let told = look(&third, NOW + DAY, &mut memory).unwrap();
        assert_eq!(
            (told.overdue, told.failed),
            (vec!["job 3".to_owned()], vec![])
        );
        // Over, and there again: that is a new one.
        let over = journal(vec![job(1, good, Some(NOW + 2 * DAY))]);
        assert_eq!(look(&over, NOW + 2 * DAY, &mut memory), None);
        let again = journal(vec![job(1, Some(RunState::Failed), Some(NOW + 2 * DAY))]);
        assert!(look(&again, NOW + 3 * DAY, &mut memory).is_some());
    }

    #[test]
    fn nothing_is_said_about_what_runs_is_off_or_is_not_known() {
        let mut memory = Memory::default();
        let mut running = job(1, Some(RunState::Failed), None);
        running.running = true;
        let mut off = job(2, Some(RunState::Failed), None);
        off.active = false;
        let mut old = job(3, Some(RunState::Succeeded), None);
        old.since = 0;
        assert_eq!(
            look(&journal(vec![running, off, old]), NOW, &mut memory),
            None
        );
        assert!(!may_speak(Status::Running) && may_speak(Status::Failed));
    }

    #[test]
    fn age_counts_only_as_far_as_the_schedule_says() {
        let good = Some(RunState::Succeeded);
        let old = Some(NOW - 7 * DAY);
        // Weekly: a week is as it should be, more than eight days are not.
        let mut weekly = job(1, good, old);
        weekly.overdue_after = Some(8 * DAY);
        let weekly = journal(vec![weekly]);
        assert_eq!(look(&weekly, NOW, &mut Memory::default()), None);
        assert!(look(&weekly, NOW + DAY, &mut Memory::default()).is_some());
        // Without a schedule age says nothing, a failure does.
        let mut manual = job(2, good, Some(NOW - 90 * DAY));
        manual.overdue_after = None;
        assert_eq!(
            look(&journal(vec![manual.clone()]), NOW, &mut Memory::default()),
            None
        );
        manual.last = Some(RunState::Failed);
        let told = look(&journal(vec![manual]), NOW, &mut Memory::default()).unwrap();
        assert_eq!(told.failed, ["job 2"]);
    }

    #[test]
    fn a_notice_that_could_not_be_shown_is_told_after_a_pause() {
        let failed = journal(vec![job(1, Some(RunState::Failed), Some(NOW))]);
        let mut memory = Memory::default();
        let cannot = |_: &Reminder| Err(io::Error::other("no taskbar"));
        assert!(remind(&failed, NOW, &mut memory, cannot).is_err());
        // Nothing to note: after a new start it is told at once.
        assert_eq!((memory.shown, memory.told.len()), (0, 0));
        let not_yet = |_: &Reminder| panic!("too soon");
        assert!(!remind(&failed, NOW + RETRY - 1, &mut memory, not_yet).unwrap());
        let mut told = Vec::new();
        let show = |due: &Reminder| {
            told.clone_from(&due.failed);
            Ok(())
        };
        assert!(remind(&failed, NOW + RETRY, &mut memory, show).unwrap());
        assert_eq!(told, ["job 1"]);
        assert_eq!(memory.told.len(), 1);
    }

    #[test]
    fn what_was_told_is_kept() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp")
            .join(format!("tray-reminder-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(Memory::load(&dir), Memory::default());
        let memory = Memory {
            shown: NOW,
            told: [4].into(),
            failed_at: None,
        };
        memory.save(&dir).unwrap();
        memory.save(&dir).unwrap();
        assert_eq!(Memory::load(&dir), memory);
        fs::remove_dir_all(&dir).unwrap();
    }
}
