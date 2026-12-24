//! When the jobs are due. The agent keeps the schedule itself, in the device's own time zone, and
//! notes in a file how far it got, so a time that passed while the device was off is caught up
//! once. The file holds no names of files.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hangar_backup_protocol::{BackupKind, Job, Schedule};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ToSpan as _, ZonedDateTime};
use serde::{Deserialize, Serialize};

use crate::access::write_private;

const FILE_NAME: &str = "schedule.json";
/// A backup that is not made so long after its time is called late.
const LATE: SignedDuration = SignedDuration::from_mins(10);

/// The times of one job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Times {
    schedules: Vec<Schedule>,
    /// Every time up to this one is done.
    done: Timestamp,
    /// A backup waits or runs for a later one. Not in the file: one that the end of the agent cut
    /// off is due again.
    #[serde(skip)]
    ordered: bool,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    /// [`crate::Access::origin`].
    origin: String,
    jobs: BTreeMap<i64, Times>,
}

pub struct Clock {
    path: PathBuf,
    origin: String,
    jobs: BTreeMap<i64, Times>,
}

/// A backup whose time has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    pub job_id: i64,
    pub kind: BackupKind,
    /// To be given back with [`Clock::done`]: every time up to this one counts with it.
    pub until: Timestamp,
}

impl Clock {
    /// Without a readable file of this access every time before now is past.
    pub fn load(dir: &Path, origin: &str) -> Self {
        let path = dir.join(FILE_NAME);
        let jobs = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Stored>(&text).ok())
            .filter(|stored| stored.origin == origin)
            .map_or_else(BTreeMap::new, |stored| stored.jobs);
        Self {
            path,
            origin: origin.to_owned(),
            jobs,
        }
    }

    /// Takes the jobs over as the admin has set them. A time counts only from the moment its
    /// schedule was first seen here: a new job has not missed anything.
    pub fn set_jobs(&mut self, jobs: &[Job], now: Timestamp) -> io::Result<()> {
        let mut next = BTreeMap::new();
        for job in jobs {
            let schedules = &job.settings.schedules;
            if !job.settings.enabled || schedules.is_empty() {
                continue;
            }
            let known = self.jobs.get(&job.id);
            let times = match known.filter(|times| times.schedules == *schedules) {
                Some(times) => times.clone(),
                None => Times {
                    schedules: schedules.clone(),
                    done: now,
                    ordered: known.is_some_and(|times| times.ordered),
                },
            };
            next.insert(job.id, times);
        }
        if next == self.jobs {
            return Ok(());
        }
        self.jobs = next;
        self.save()
    }

    /// The backups to make now. Each job is named once, until [`Clock::done`] or [`Clock::drop`]
    /// is called for it.
    pub fn due(&mut self, now: Timestamp, zone: &TimeZone) -> Vec<Due> {
        let mut due = Vec::new();
        for (&job_id, times) in &mut self.jobs {
            // The clock was ahead and has been put right.
            times.done = times.done.min(now);
            if times.ordered {
                continue;
            }
            let passed = times
                .schedules
                .iter()
                .filter(|schedule| has_passed(schedule, times.done, now, zone))
                .map(|schedule| schedule.kind);
            if let Some(kind) = passed.max_by_key(|kind| thoroughness(*kind)) {
                times.ordered = true;
                due.push(Due {
                    job_id,
                    kind,
                    until: now,
                });
            }
        }
        due
    }

    /// A backup of this kind that somebody ordered begins: it stands for the job's missed time when
    /// it reads as much as that wants, and then this is what [`Clock::done`] is given.
    pub fn claim(
        &mut self,
        job_id: i64,
        kind: BackupKind,
        now: Timestamp,
        zone: &TimeZone,
    ) -> Option<Timestamp> {
        let times = self.jobs.get_mut(&job_id).filter(|times| !times.ordered)?;
        let passed = times
            .schedules
            .iter()
            .filter(|schedule| has_passed(schedule, times.done, now, zone))
            .map(|schedule| thoroughness(schedule.kind))
            .max()?;
        times.ordered = thoroughness(kind) >= passed;
        times.ordered.then_some(now)
    }

    /// The first time of any job after `after`.
    pub fn next(&self, after: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let schedules = self.jobs.values().flat_map(|times| &times.schedules);
        schedules
            .filter_map(|schedule| next_time(schedule, after, zone))
            .min()
    }

    /// Whether a time has come that no backup was ordered for yet.
    pub fn has_due(&self, now: Timestamp, zone: &TimeZone) -> bool {
        self.jobs.values().any(|times| {
            let mut schedules = times.schedules.iter();
            !times.ordered && schedules.any(|one| has_passed(one, times.done, now, zone))
        })
    }

    /// The jobs whose backup should long have been made, whatever keeps it: the device was off, or
    /// the server does not answer.
    pub fn late(&self, now: Timestamp, zone: &TimeZone) -> Vec<i64> {
        let is_late = |times: &Times| {
            let long_ago = now - LATE;
            let mut schedules = times.schedules.iter();
            schedules.any(|schedule| has_passed(schedule, times.done, long_ago, zone))
        };
        let late = self.jobs.iter().filter(|(_, times)| is_late(times));
        late.map(|(id, _)| *id).collect()
    }

    /// The backup for every time up to `until` was made, or failed in a way that the next time
    /// may do better.
    pub fn done(&mut self, job_id: i64, until: Timestamp) -> io::Result<()> {
        let Some(times) = self.jobs.get_mut(&job_id) else {
            return Ok(());
        };
        times.ordered = false;
        times.done = times.done.max(until);
        self.save()
    }

    /// Nothing came of it: the job is due again.
    pub fn drop(&mut self, job_id: i64) {
        if let Some(times) = self.jobs.get_mut(&job_id) {
            times.ordered = false;
        }
    }

    /// Complete or as it was before.
    fn save(&self) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(&Stored {
            origin: self.origin.clone(),
            jobs: self.jobs.clone(),
        })?;
        let temporary = self.path.with_added_extension("tmp");
        let _ = fs::remove_file(&temporary);
        write_private(&temporary, &text).and_then(|()| fs::rename(&temporary, &self.path))
    }
}

/// When several times passed at once, one backup stands for all of them: the one that reads most.
pub fn thoroughness(kind: BackupKind) -> u8 {
    match kind {
        BackupKind::Incremental => 0,
        BackupKind::Differential => 1,
        BackupKind::Full => 2,
    }
}

/// Whether one of its times lies after `done` and not after `now`. The last eight days tell: every
/// weekday is among them.
fn has_passed(schedule: &Schedule, done: Timestamp, now: Timestamp, zone: &TimeZone) -> bool {
    let today = ZonedDateTime::new(now, zone.clone()).date();
    (0..=7).any(|days| {
        let Ok(date) = today.checked_sub(days.days()) else {
            return false;
        };
        let weekday = date.weekday().to_monday_zero_offset();
        if !schedule
            .weekdays
            .iter()
            .any(|day| i8::try_from(*day) == Ok(weekday))
        {
            return false;
        }
        let (Ok(hour), Ok(minute)) = (
            i8::try_from(schedule.minute / 60),
            i8::try_from(schedule.minute % 60),
        ) else {
            return false;
        };
        // A time the clocks jump over in spring is the one after the jump, one that comes twice in
        // autumn is the first.
        date.at(hour, minute, 0, 0)
            .to_zoned_datetime(zone.clone())
            .is_ok_and(|time| done < time.timestamp() && time.timestamp() <= now)
    })
}

/// The first time of this schedule after `after`; a week holds every weekday.
fn next_time(schedule: &Schedule, after: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
    let (hour, minute) = (schedule.minute / 60, schedule.minute % 60);
    let (hour, minute) = (i8::try_from(hour).ok()?, i8::try_from(minute).ok()?);
    let today = ZonedDateTime::new(after, zone.clone()).date();
    (0..=7)
        .filter_map(|days| today.checked_add(days.days()).ok())
        .filter(|date| {
            let weekday = date.weekday().to_monday_zero_offset();
            u8::try_from(weekday).is_ok_and(|day| schedule.weekdays.contains(&day))
        })
        .filter_map(|date| {
            let time = date.at(hour, minute, 0, 0).to_zoned_datetime(zone.clone());
            time.ok().map(|time| time.timestamp())
        })
        .find(|time| *time > after)
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::{JobSettings, Retention};

    use super::*;
    use crate::testutil::TempDir;

    const EVERY_DAY: &[u8] = &[0, 1, 2, 3, 4, 5, 6];

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn berlin() -> TimeZone {
        TimeZone::get("Europe/Berlin").unwrap()
    }

    fn schedule(kind: BackupKind, weekdays: &[u8], hour: u16, minute: u16) -> Schedule {
        Schedule {
            kind,
            weekdays: weekdays.to_vec(),
            minute: hour * 60 + minute,
        }
    }

    fn job(schedules: Vec<Schedule>) -> Job {
        Job {
            id: 1,
            device_id: 1,
            settings: JobSettings {
                name: "Test".into(),
                enabled: true,
                method: Default::default(),
                paths: vec!["/a".into()],
                excludes: Vec::new(),
                schedules,
                retention: Retention::default(),
                image: None,
                hooks: None,
                on_connect: None,
            },
        }
    }

    /// What is due at each of these moments, when every backup is made at once.
    fn kinds(clock: &mut Clock, moments: &[&str]) -> Vec<Option<BackupKind>> {
        let mut kinds = Vec::new();
        for moment in moments {
            let due = clock.due(at(moment), &berlin()).pop();
            if let Some(due) = due {
                clock.done(due.job_id, due.until).unwrap();
            }
            kinds.push(due.map(|due| due.kind));
        }
        kinds
    }

    #[test]
    fn a_time_is_due_once_in_the_time_zone_of_the_device() {
        use BackupKind::{Full, Incremental};
        let dir = TempDir::new("schedule-due");
        let mut clock = Clock::load(dir.path(), "here");
        // 2026-12-14 is a Monday. In winter Berlin is one hour ahead.
        let schedules = vec![
            schedule(Incremental, &[0, 1, 2, 3, 4, 5], 12, 30),
            schedule(Full, &[6], 12, 30),
        ];
        clock
            .set_jobs(&[job(schedules)], at("2026-12-14T11:00Z"))
            .unwrap();
        let moments = [
            "2026-12-14T11:29:59Z",
            "2026-12-14T11:30:00Z",
            "2026-12-14T11:30:30Z",
            "2026-12-15T11:29:59Z",
            "2026-12-15T11:31:00Z",
            // Off until Monday: one backup for all the days, and the full one of Sunday counts.
            "2026-12-21T08:00:00Z",
            "2026-12-21T08:01:00Z",
            "2026-12-21T11:30:00Z",
            // Off for months.
            "2027-04-01T00:00:00Z",
        ];
        let expected = [
            None,
            Some(Incremental),
            None,
            None,
            Some(Incremental),
            Some(Full),
            None,
            Some(Incremental),
            Some(Full),
        ];
        assert_eq!(kinds(&mut clock, &moments), expected);
    }

    #[test]
    fn the_change_of_the_clocks_neither_skips_nor_repeats_a_backup() {
        let dir = TempDir::new("schedule-dst");
        for (begin, times) in [
            // 2026-03-29, 02:30 does not exist and becomes 03:30.
            (
                "2026-03-29T00:00Z",
                [
                    "2026-03-29T01:29Z",
                    "2026-03-29T01:30Z",
                    "2026-03-29T02:30Z",
                ],
            ),
            // 2026-10-25, 02:30 comes twice.
            (
                "2026-10-25T00:00Z",
                [
                    "2026-10-25T00:29Z",
                    "2026-10-25T00:30Z",
                    "2026-10-25T01:30Z",
                ],
            ),
        ] {
            let mut clock = Clock::load(&dir.path().join(&begin[..10]), "here");
            fs::create_dir_all(dir.path().join(&begin[..10])).unwrap();
            let jobs = [job(vec![schedule(BackupKind::Full, EVERY_DAY, 2, 30)])];
            clock.set_jobs(&jobs, at(begin)).unwrap();
            let due = kinds(&mut clock, &times);
            assert_eq!(due, [None, Some(BackupKind::Full), None], "{begin}");
        }
    }

    #[test]
    fn the_next_time_is_the_earliest_of_all_schedules() {
        let dir = TempDir::new("schedule-next");
        let mut clock = Clock::load(dir.path(), "here");
        // 2026-12-14 is a Monday.
        let jobs = [job(vec![
            schedule(BackupKind::Full, &[6], 3, 0),
            schedule(BackupKind::Incremental, &[0, 2], 12, 30),
        ])];
        clock.set_jobs(&jobs, at("2026-12-14T00:00Z")).unwrap();
        let next = |time| clock.next(at(time), &berlin());
        assert_eq!(next("2026-12-14T11:29Z"), Some(at("2026-12-14T11:30Z")));
        assert_eq!(next("2026-12-14T11:30Z"), Some(at("2026-12-16T11:30Z")));
        assert_eq!(next("2026-12-16T12:00Z"), Some(at("2026-12-20T02:00Z")));
        let empty = Clock::load(&dir.path().join("none"), "here");
        assert_eq!(empty.next(at("2026-12-14T00:00Z"), &berlin()), None);
    }

    #[test]
    fn what_passed_while_the_agent_was_off_is_caught_up_once() {
        let dir = TempDir::new("schedule-file");
        let jobs = [job(vec![schedule(BackupKind::Full, EVERY_DAY, 12, 0)])];
        let mut clock = Clock::load(dir.path(), "here");
        clock.set_jobs(&jobs, at("2026-12-14T12:00Z")).unwrap();
        let next = at("2026-12-15T12:00Z");
        assert_eq!(clock.due(next, &berlin()).len(), 1);
        assert!(clock.due(next, &berlin()).is_empty(), "it waits or runs");
        // Noon in Berlin was an hour ago.
        assert_eq!(clock.late(next, &berlin()), [1]);
        assert!(clock.late(at("2026-12-15T11:09Z"), &berlin()).is_empty());

        // The agent ended in the middle of it.
        let mut clock = Clock::load(dir.path(), "here");
        clock.set_jobs(&jobs, next).unwrap();
        let due = clock.due(next, &berlin());
        assert_eq!(due.len(), 1);
        clock.drop(1);
        assert_eq!(clock.due(next, &berlin()), due);
        assert_eq!(clock.late(next, &berlin()), [1], "nothing came of it");
        clock.done(1, next).unwrap();
        assert!(clock.late(next, &berlin()).is_empty());
        let other = Clock::load(dir.path(), "other");
        assert!(other.jobs.is_empty(), "the notes of another access");

        let mut clock = Clock::load(dir.path(), "here");
        clock.set_jobs(&jobs, next).unwrap();
        assert!(clock.due(next, &berlin()).is_empty());
        // Nobody knows what a damaged file said.
        fs::write(dir.path().join(FILE_NAME), b"{").unwrap();
        assert!(Clock::load(dir.path(), "here").jobs.is_empty());
    }

    #[test]
    fn new_changed_and_disabled_jobs_have_missed_nothing() {
        let dir = TempDir::new("schedule-jobs");
        let mut clock = Clock::load(dir.path(), "here");
        let mut one = job(vec![schedule(BackupKind::Full, EVERY_DAY, 12, 0)]);
        clock
            .set_jobs(std::slice::from_ref(&one), at("2026-12-14T12:00Z"))
            .unwrap();
        let later = at("2026-12-16T12:00Z");
        // Another name changes nothing about the times.
        one.settings.name = "Other".into();
        clock.set_jobs(std::slice::from_ref(&one), later).unwrap();
        assert_eq!(clock.due(later, &berlin()).len(), 1);
        clock.drop(1);
        one.settings.enabled = false;
        clock.set_jobs(std::slice::from_ref(&one), later).unwrap();
        assert!(clock.due(later, &berlin()).is_empty());
        one.settings.enabled = true;
        clock.set_jobs(std::slice::from_ref(&one), later).unwrap();
        assert!(clock.due(later, &berlin()).is_empty());
        one.settings.schedules[0].minute += 1;
        clock.set_jobs(&[one], later).unwrap();
        assert!(clock.due(later, &berlin()).is_empty());
    }

    #[test]
    fn a_clock_that_was_ahead_does_not_stop_the_schedule() {
        let dir = TempDir::new("schedule-ahead");
        let mut clock = Clock::load(dir.path(), "here");
        let jobs = [job(vec![schedule(BackupKind::Full, EVERY_DAY, 12, 0)])];
        clock.set_jobs(&jobs, at("2099-01-01T00:00Z")).unwrap();
        let moments = ["2026-12-14T12:00Z", "2026-12-15T12:00Z"];
        assert_eq!(kinds(&mut clock, &moments), [None, Some(BackupKind::Full)]);
    }
}
