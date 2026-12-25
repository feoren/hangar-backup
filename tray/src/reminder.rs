//! When the icon reminds on the desktop (ADR 0006): a job had no good backup for longer than its
//! schedule allows (the agent says how long), its last one failed, the server has given no answer
//! for hours (the agent says so) or the agent's service does not run. Each trouble is told once;
//! about jobs at most once a day, and about server and agent at most once a day.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use hangar_backup_agent::{Journal, Link, Status, Streak};
use hangar_backup_protocol::RunState;
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "reminder.json";
const DAY: i64 = 24 * 60 * 60;
/// After a notice that could not be shown, before the next try.
const RETRY: i64 = 10 * 60;
/// How long the service has to be silent while the computer is awake: longer than the delayed start
/// after the computer's, an installation and an update with its way back take.
const STOPPED_AFTER: Duration = Duration::from_secs(15 * 60);
/// The icon looks every two seconds; after a longer gap the computer has slept.
const LOOK_GAP: Duration = Duration::from_secs(60);

/// What keeps every backup from being made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outage {
    /// The service of the agent does not run.
    Agent,
    /// The agent runs, and its server has given no answer for hours.
    Server,
}

/// How long the icon has seen the service silent.
#[derive(Debug, Default)]
pub struct Watch {
    silent: Streak,
}

impl Watch {
    /// `alive`: the agent whose journal this is has written lately. `service`: it is the installed
    /// one, which is expected to run; one started by hand ends when its user likes.
    pub fn look(
        &mut self,
        alive: bool,
        service: bool,
        journal: Option<&Journal>,
        now: SystemTime,
    ) -> Option<Outage> {
        // Without a job there is nothing to miss, and a pause is meant.
        let waited = journal.filter(|journal| {
            journal.jobs.iter().any(|job| job.active) && !paused(journal, seconds(now))
        });
        if waited.is_none() || alive || !service {
            self.silent.end();
            let lost = waited.is_some_and(|journal| journal.link == Link::Lost);
            return (alive && lost).then_some(Outage::Server);
        }
        (self.silent.note(now, LOOK_GAP) >= STOPPED_AFTER).then_some(Outage::Agent)
    }
}

fn paused(journal: &Journal, now: i64) -> bool {
    let pause = journal.pause;
    pause.is_some_and(|pause| pause.until.is_none_or(|until| until > now))
}

/// Seconds since 1970.
pub fn seconds(now: SystemTime) -> i64 {
    let since = now.duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

/// What was told, kept in the user's folder so a new start does not tell it again.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// When the last reminder was shown, in seconds since 1970.
    shown: i64,
    /// The jobs whose present trouble was told.
    told: BTreeSet<i64>,
    /// When the last notice about server or agent was shown.
    outage_shown: i64,
    /// Which of those troubles were told and are not over.
    outages: BTreeSet<Outage>,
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
    if news.is_empty() || within_a_day(memory.shown, now) {
        return None;
    }
    memory.shown = now;
    memory.told.extend(news);
    Some(reminder)
}

/// A clock that was set back must not silence a notice for longer.
fn within_a_day(shown: i64, now: i64) -> bool {
    shown <= now && now - shown < DAY
}

fn just_failed(memory: &Memory, now: i64) -> bool {
    let pause = |failed: i64| failed <= now && now - failed < RETRY;
    memory.failed_at.is_some_and(pause)
}

/// What [`remind_outage`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Told {
    /// A notice was shown now.
    pub shown: bool,
    /// `memory` holds something new to keep.
    pub changed: bool,
}

/// Tells of `outage` through `show`, once for as long as it lasts. `over`: the agent runs and its
/// server answers, so whatever was told is past.
pub fn remind_outage(
    outage: Option<Outage>,
    over: bool,
    now: i64,
    memory: &mut Memory,
    show: impl FnOnce(Outage) -> io::Result<()>,
) -> io::Result<Told> {
    let before = memory.outages.len();
    if over {
        memory.outages.clear();
    }
    let mut told = Told {
        shown: false,
        changed: before != memory.outages.len(),
    };
    let due = outage.filter(|outage| {
        !memory.outages.contains(outage) && !within_a_day(memory.outage_shown, now)
    });
    if let Some(outage) = due.filter(|_| !just_failed(memory, now)) {
        if let Err(error) = show(outage) {
            memory.failed_at = Some(now);
            return Err(error);
        }
        memory.failed_at = None;
        memory.outage_shown = now;
        memory.outages.insert(outage);
        told = Told {
            shown: true,
            changed: true,
        };
    }
    Ok(told)
}

/// Shows what is due through `show`. Only what was shown counts as told. `true` when `memory` holds
/// something new to keep.
pub fn remind(
    journal: &Journal,
    now: i64,
    memory: &mut Memory,
    show: impl FnOnce(&Reminder) -> io::Result<()>,
) -> io::Result<bool> {
    if just_failed(memory, now) {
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
    use hangar_backup_agent::{JobLine, Paused};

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
            outage_shown: NOW,
            outages: [Outage::Server].into(),
            failed_at: None,
        };
        memory.save(&dir).unwrap();
        memory.save(&dir).unwrap();
        assert_eq!(Memory::load(&dir), memory);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What an earlier version noted stays noted.
    #[test]
    fn a_note_of_an_earlier_version_is_read() {
        let memory: Memory = serde_json::from_str(r#"{"shown":5,"told":[4]}"#).unwrap();
        assert_eq!((memory.shown, memory.told.len()), (5, 1));
    }

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// Looks every half minute from `from` for `seconds`; what the last look says.
    fn watch(
        watch: &mut Watch,
        journal: &Journal,
        service: bool,
        from: u64,
        seconds: u64,
    ) -> Option<Outage> {
        let looks = (0..=seconds).step_by(30);
        let looks =
            looks.map(|second| watch.look(false, service, Some(journal), at(from + second)));
        looks.last().flatten()
    }

    #[test]
    fn a_silent_service_is_an_outage_after_a_quarter_hour_awake() {
        let jobs = journal(vec![job(1, Some(RunState::Succeeded), Some(NOW))]);
        let mut own = Watch::default();
        assert_eq!(watch(&mut own, &jobs, true, 0, 14 * 60), None);
        assert_eq!(
            watch(&mut own, &jobs, true, 14 * 60 + 30, 30),
            Some(Outage::Agent)
        );
        // Asleep since: it gets the whole time again.
        assert_eq!(watch(&mut own, &jobs, true, 50_000, 14 * 60), None);
        // It writes again, as after an update, and the count is gone.
        assert_eq!(own.look(true, true, Some(&jobs), at(50_870)), None);
        assert_eq!(watch(&mut own, &jobs, true, 50_900, 14 * 60), None);
        // One that somebody runs by hand is not expected to.
        assert_eq!(watch(&mut Watch::default(), &jobs, false, 0, 3600), None);
    }

    #[test]
    fn a_lost_server_is_an_outage_of_a_living_agent() {
        let mut lost = journal(vec![job(1, Some(RunState::Succeeded), Some(NOW))]);
        lost.link = Link::Lost;
        let mut own = Watch::default();
        assert_eq!(
            own.look(true, true, Some(&lost), at(1000)),
            Some(Outage::Server)
        );
        // What a dead agent has left says nothing about the server.
        assert_eq!(own.look(false, true, Some(&lost), at(1002)), None);
    }

    #[test]
    fn a_pause_and_a_computer_without_a_job_are_no_outage() {
        let mut paused = journal(vec![job(1, None, None)]);
        paused.link = Link::Lost;
        for until in [None, Some(10_000)] {
            paused.pause = Some(Paused { until });
            let mut own = Watch::default();
            assert_eq!(own.look(true, true, Some(&paused), at(1000)), None);
            assert_eq!(watch(&mut own, &paused, true, 1000, 3600), None);
        }
        // Over by now, although the agent that stopped could not take it out of the journal.
        paused.pause = Some(Paused { until: Some(500) });
        assert_eq!(
            watch(&mut Watch::default(), &paused, true, 1000, 3600),
            Some(Outage::Agent)
        );
        let mut off = job(1, None, None);
        off.active = false;
        let mut own = Watch::default();
        assert_eq!(watch(&mut own, &journal(vec![off]), true, 0, 3600), None);
        assert_eq!(own.look(false, true, None, at(4000)), None);
    }

    #[test]
    fn an_outage_is_told_once_and_at_most_once_a_day() {
        let mut memory = Memory::default();
        let tell = |memory: &mut Memory, outage, over, now| {
            let told = remind_outage(outage, over, now, memory, |_| Ok(()));
            told.unwrap().shown
        };
        let (server, agent) = (Some(Outage::Server), Some(Outage::Agent));
        // A reminder about a job does not hold this back.
        memory.shown = NOW;
        assert!(tell(&mut memory, server, false, NOW));
        assert!(!tell(&mut memory, server, false, NOW + 3 * DAY));
        // Over and there again within the day: not yet.
        assert!(!tell(&mut memory, None, true, NOW + 60));
        assert!(!tell(&mut memory, server, false, NOW + DAY - 1));
        assert!(tell(&mut memory, server, false, NOW + DAY));
        // The other trouble waits for its day too.
        assert!(!tell(&mut memory, agent, false, NOW + DAY + 1));
        assert!(tell(&mut memory, agent, false, NOW + 2 * DAY));
        // Not shown, not told.
        let mut memory = Memory::default();
        let cannot = |_| Err(io::Error::other("no taskbar"));
        assert!(remind_outage(agent, false, NOW, &mut memory, cannot).is_err());
        assert!(!tell(&mut memory, agent, false, NOW + RETRY - 1));
        assert!(tell(&mut memory, agent, false, NOW + RETRY));
    }
}
