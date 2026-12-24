//! Jobs that back up when their drive is there (ADR 0007): when that is, and which paths of the
//! job lie on the drive. The time of the last good backup is kept over a restart.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hangar_backup_protocol::ease::Drive;
use hangar_backup_protocol::reason;
use hangar_backup_protocol::{Job, OnConnect};
use serde::{Deserialize, Serialize};

use crate::access::write_private;
use crate::shared::Said;

const FILE: &str = "connected.json";

#[derive(Serialize, Deserialize, Default)]
struct Stored {
    origin: String,
    /// When each job was last backed up well, in milliseconds since 1970.
    good: HashMap<i64, i64>,
    /// Where the drive of each job was when the paths of the job lay on it.
    #[serde(default)]
    place: HashMap<i64, String>,
    /// When a backup of a job was last begun for its drive, since that is there. Kept over a
    /// restart: one that takes the agent down must not begin anew with each.
    #[serde(default)]
    tried: HashMap<i64, i64>,
}

pub struct Connections {
    path: PathBuf,
    stored: Stored,
}

impl Connections {
    pub fn load(dir: &Path, origin: &str) -> Self {
        let path = dir.join(FILE);
        let stored = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Stored>(&text).ok())
            .filter(|stored| stored.origin == origin)
            .unwrap_or_else(|| Stored {
                origin: origin.to_owned(),
                good: HashMap::new(),
                place: HashMap::new(),
                tried: HashMap::new(),
            });
        Self { path, stored }
    }

    /// Whether the drive of the job, being there or not, wants a backup now. One that did not
    /// succeed is not tried again before `every_hours` or until the drive was away.
    pub fn due(&mut self, job: i64, wanted: &OnConnect, there: bool, now_ms: i64) -> bool {
        if !there {
            // Without the note it is only tried later.
            let _ = self.given_up(job);
            return false;
        }
        let every = Duration::from_secs(u64::from(wanted.every_hours) * 3600);
        let within = |times: &HashMap<i64, i64>| {
            times.get(&job).is_some_and(|then| {
                let since = now_ms.saturating_sub(*then);
                // A clock that was set back must not stop the backups for years.
                (0..every.as_millis() as i64).contains(&since)
            })
        };
        !within(&self.stored.good) && !within(&self.stored.tried)
    }

    pub fn begun(&mut self, job: i64, now_ms: i64) -> io::Result<()> {
        self.stored.tried.insert(job, now_ms);
        self.save()
    }

    /// The order was given up before it began, or the drive is away.
    pub fn given_up(&mut self, job: i64) -> io::Result<()> {
        match self.stored.tried.remove(&job) {
            Some(_) => self.save(),
            None => Ok(()),
        }
    }

    pub fn good(&mut self, job: i64, now_ms: i64) -> io::Result<()> {
        self.stored.good.insert(job, now_ms);
        self.save()
    }

    pub fn place(&self, job: i64) -> Option<String> {
        self.stored.place.get(&job).cloned()
    }

    /// Notes where the drive is, while paths of the job lie on it. The system's own is never away.
    pub fn seen(&mut self, job: &Job, drive: &Drive) -> io::Result<()> {
        let on = |path: &String| under(path, &drive.path);
        if drive.system
            || !job.settings.paths.iter().any(on)
            || self.stored.place.get(&job.id) == Some(&drive.path)
        {
            return Ok(());
        }
        self.stored.place.insert(job.id, drive.path.clone());
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let text = serde_json::to_vec(&self.stored)?;
        let temporary = self.path.with_added_extension("tmp");
        let _ = fs::remove_file(&temporary);
        write_private(&temporary, &text).and_then(|()| fs::rename(&temporary, &self.path))
    }
}

/// Whether `path` is `root` or lies below it.
pub fn under(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    let Some(head) = path.get(..root.len()) else {
        return false;
    };
    let same = match cfg!(windows) {
        true => head.eq_ignore_ascii_case(root),
        false => head == root,
    };
    same && matches!(path.as_bytes().get(root.len()), None | Some(b'/'))
}

/// Whether a path of the job lies on the drive.
pub fn touches(job: &Job, drive: &Drive) -> bool {
    let on = |path: &String| under(path, &drive.path);
    job.settings.paths.iter().any(on)
}

/// What a run of the job can take.
pub struct Sorted {
    /// The drive of the job, when it is there.
    pub drive: Option<Drive>,
    pub walk: Vec<String>,
    /// Paths that mean the drive while something else is there.
    pub missing: Vec<String>,
}

impl Sorted {
    /// Whether a run takes all the job has on the drive. One that is there under another letter,
    /// with none of the paths on it, is not backed up at all.
    pub fn whole_drive(&self, job: &Job) -> bool {
        self.drive.as_ref().is_some_and(|drive| touches(job, drive)) && self.missing.is_empty()
    }
}

/// A path means the drive when it lies where that was last seen; before it was ever seen, when it
/// lies on another removable drive. Every other path is taken as it is, so a job with more on the
/// system's drive goes on without the one that waits.
pub fn sort_paths(job: &Job, wanted: &OnConnect, drives: &[Drive], place: Option<&str>) -> Sorted {
    let drive = drives
        .iter()
        .find(|drive| drive.volume.as_ref() == Some(&wanted.volume));
    // Where it was seen says nothing once the admin has set other paths.
    let place = place.filter(|place| job.settings.paths.iter().any(|path| under(path, place)));
    let (mut walk, mut missing) = (Vec::new(), Vec::new());
    for path in &job.settings.paths {
        let holding = drives
            .iter()
            .filter(|drive| under(path, &drive.path))
            .max_by_key(|drive| drive.path.len());
        let on_it = holding.is_some_and(|holding| holding.volume.as_ref() == Some(&wanted.volume));
        let meant = !on_it
            && match place {
                Some(place) => under(path, place),
                None => holding.is_some_and(|holding| holding.removable),
            };
        match meant {
            true => missing.push(path.clone()),
            false => walk.push(path.clone()),
        }
    }
    Sorted {
        drive: drive.cloned(),
        walk,
        missing,
    }
}

/// Why paths that mean the drive cannot be taken.
pub fn away(drive: Option<&Drive>) -> Said {
    match drive {
        Some(drive) => {
            let text = format!(
                "The drive is at \"{}\" now; the paths of the job are elsewhere.",
                drive.path
            );
            Said::about(reason::DRIVE_MOVED, drive.path.clone(), text)
        }
        None => Said::new(reason::DRIVE_MISSING, "The drive of the job is not there."),
    }
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::JobSettings;

    use super::*;
    use crate::testutil::TempDir;

    const HOUR: i64 = 3_600_000;

    fn daily() -> OnConnect {
        OnConnect {
            volume: "v".into(),
            every_hours: 24,
        }
    }

    #[test]
    fn once_within_the_hours_also_after_a_restart() {
        let dir = TempDir::new("connected");
        let mut connections = Connections::load(dir.path(), "here");
        assert!(!connections.due(1, &daily(), false, 0));
        assert!(connections.due(1, &daily(), true, 0));
        connections.begun(1, 0).unwrap();
        assert!(!connections.due(1, &daily(), true, 0), "it was tried");
        // Away and there again: tried anew while nothing good came of it.
        assert!(!connections.due(1, &daily(), false, 0));
        assert!(connections.due(1, &daily(), true, 0));
        connections.good(1, 100 * HOUR).unwrap();
        let mut again = Connections::load(dir.path(), "here");
        assert!(!again.due(1, &daily(), true, 123 * HOUR));
        assert!(again.due(1, &daily(), true, 124 * HOUR));
        let set_back = again.due(1, &daily(), true, 50 * HOUR);
        assert!(set_back, "the clock was set back");
        let mut other = Connections::load(dir.path(), "there");
        assert!(other.due(1, &daily(), true, 101 * HOUR));
    }

    /// Else a backup that takes the agent down is begun anew at every start.
    #[test]
    fn a_try_is_remembered_over_a_restart() {
        let dir = TempDir::new("connected-tried");
        let mut connections = Connections::load(dir.path(), "here");
        assert!(connections.due(1, &daily(), true, 0));
        connections.begun(1, 0).unwrap();
        let mut again = Connections::load(dir.path(), "here");
        assert!(!again.due(1, &daily(), true, HOUR));
        assert!(again.due(1, &daily(), true, 24 * HOUR));
    }

    /// The admin changed the paths while the drive was away: where it was seen says nothing then.
    /// A removable drive whose volume is called like its path.
    fn drive(path: &str) -> Drive {
        Drive {
            path: path.into(),
            label: None,
            volume: Some(path.to_owned()),
            removable: true,
            system: false,
            size: 0,
            free: 0,
        }
    }

    fn job(paths: &[&str]) -> Job {
        Job {
            id: 1,
            device_id: 1,
            settings: JobSettings {
                name: "n".into(),
                enabled: true,
                method: Default::default(),
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                excludes: Vec::new(),
                schedules: Vec::new(),
                retention: Default::default(),
                image: None,
                hooks: None,
                on_connect: Some(daily()),
            },
        }
    }

    #[test]
    fn a_place_no_path_lies_on_counts_as_never_seen() {
        let sorted = sort_paths(&job(&["/f/photos"]), &daily(), &[drive("/f")], Some("/e"));
        assert_eq!(sorted.missing, ["/f/photos"]);
    }

    /// Else no backup begins for hours once it is where the paths say.
    #[test]
    fn a_drive_under_another_letter_is_not_backed_up() {
        let whole = |paths: &[&str], drives: &[Drive]| {
            let job = job(paths);
            let wanted = OnConnect {
                volume: "D:".into(),
                every_hours: 24,
            };
            sort_paths(&job, &wanted, drives, None).whole_drive(&job)
        };
        assert!(!whole(&["C:/a", "Z:/photos"], &[drive("D:")]));
        assert!(whole(&["C:/a", "D:/photos"], &[drive("D:")]));
        assert!(!whole(&["C:/a", "D:/photos"], &[]), "it is away");
        let other = [drive("D:"), drive("E:")];
        assert!(!whole(&["D:/a", "E:/b"], &other), "one is left out");
    }

    #[test]
    fn a_job_touches_a_drive_with_one_of_its_paths() {
        assert!(touches(&job(&["E:", "E:/photos"]), &drive("E:")));
        assert!(touches(&job(&["E:/photos", "C:/x"]), &drive("E:")));
        assert!(touches(&job(&["/media/stick/a"]), &drive("/media/stick")));
        assert!(!touches(&job(&["/media/stick2"]), &drive("/media/stick")));
        assert!(touches(&job(&["/home"]), &drive("/")));
        assert!(!touches(&job(&[]), &drive("E:")));
    }
}
