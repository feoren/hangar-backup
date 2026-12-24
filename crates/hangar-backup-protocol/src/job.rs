//! Backup jobs: what is backed up, when, how, and how long it is kept.

use serde::{Deserialize, Serialize};

use crate::disk::DiskId;
use crate::image::validate_image_path;
use crate::{validate_path, PathError};

/// Every snapshot lists all files, so each one restores on its own. The kind decides which files
/// the agent reads again and which it takes over unread because size and times are unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    /// Reads every file again.
    Full,
    /// Reads what changed since the last successful backup of any kind.
    Incremental,
    /// Reads what changed since the last successful full backup.
    Differential,
}

/// What a job makes between its full backups. One or the other for as long as the job exists: mixed,
/// nobody could tell any more what a backup builds upon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    #[default]
    Incremental,
    Differential,
}

impl Method {
    pub fn kind(self) -> BackupKind {
        match self {
            Self::Incremental => BackupKind::Incremental,
            Self::Differential => BackupKind::Differential,
        }
    }

    /// Whether a job with this method makes such backups.
    pub fn allows(self, kind: BackupKind) -> bool {
        kind == BackupKind::Full || kind == self.kind()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub kind: BackupKind,
    /// 0 is Monday, 6 is Sunday; at least one, no repeats.
    pub weekdays: Vec<u8>,
    /// Minutes after midnight in the device's own time zone, 0 to 1439.
    pub minute: u16,
}

/// Snapshots to keep; one that any set rule keeps stays. The newest successful snapshot and the
/// newest successful full one always stay. With no rule set nothing is deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    pub keep_last: Option<u32>,
    pub keep_days: Option<u32>,
}

/// What a job that backs up an image reads instead of files (ADR 0005).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageSettings {
    /// A file or a device of the device, in its own form: `\\.\PhysicalDrive1`, `/dev/sdb`,
    /// `C:\images\disk.img`. See [`validate_image_path`].
    pub source: String,
    /// The source is a whole disk, found by this identity; `source` is then only where it was seen
    /// last. Only for devices whose agent names [`crate::agent::FEATURE_DISKS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskId>,
}

/// Programs the device runs before and after each backup of a job, such as an export of a database.
/// They are named and never described: only somebody with administrator rights at the device can put
/// one into its hook folder, so whoever takes over the server cannot run what they like (ADR 0006).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hooks {
    /// When it fails, the backup does not begin and counts as failed.
    pub before: Option<String>,
    /// Runs also when the backup failed; its own failure is a warning.
    pub after: Option<String>,
}

/// Whether this can be the name of a program in the hook folder: a plain file name of ASCII letters,
/// digits, `-`, `_` and `.`, up to 100, that begins with a letter or digit.
pub fn is_hook_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    (1..=100).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.ends_with('.')
        && name.chars().all(plain)
}

/// What the admin sets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "GivenSettings")]
pub struct JobSettings {
    pub name: String,
    pub enabled: bool,
    pub method: Method,
    /// Absolute files and folders on the device, in the form of `Entry::path`.
    pub paths: Vec<String>,
    /// Glob patterns (`*`, `**`, `?`) against the path; one without a slash matches a name at any
    /// depth, such as `node_modules` or `*.tmp`.
    pub excludes: Vec<String>,
    pub schedules: Vec<Schedule>,
    pub retention: Retention,
    /// What a job backs up is either files or an image, for as long as the job exists: with an image
    /// `paths` and `excludes` are empty and every backup is a full one, because every run reads the
    /// whole source again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageSettings>,
    /// Only for devices whose agent names [`crate::agent::FEATURE_HOOKS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Hooks>,
    /// Beside the schedules, never for an image. Only for devices whose agent names
    /// [`crate::agent::FEATURE_DRIVES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_connect: Option<OnConnect>,
}

/// Backs up as soon as a drive is there. The paths of the job stay as they are: when the drive has
/// another letter this time, the agent makes no backup and says so, because the same files under
/// other names would count as new ones and the old ones as deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnConnect {
    /// [`crate::ease::Drive::volume`], 1 to 200 characters without control characters.
    pub volume: String,
    /// Not again within so many hours of the last good backup, 1 to 720.
    pub every_hours: u16,
}

/// [`JobSettings`] as they are read: those from before there was a method have none.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GivenSettings {
    name: String,
    enabled: bool,
    method: Option<Method>,
    paths: Vec<String>,
    excludes: Vec<String>,
    schedules: Vec<Schedule>,
    retention: Retention,
    #[serde(default)]
    image: Option<ImageSettings>,
    #[serde(default)]
    hooks: Option<Hooks>,
    #[serde(default)]
    on_connect: Option<OnConnect>,
}

impl From<GivenSettings> for JobSettings {
    fn from(given: GivenSettings) -> Self {
        let mut schedules = given.schedules;
        let method = given.method.unwrap_or_else(|| {
            let has = |kind| schedules.iter().any(|schedule| schedule.kind == kind);
            let method = match has(BackupKind::Differential) && !has(BackupKind::Incremental) {
                true => Method::Differential,
                false => Method::Incremental,
            };
            for schedule in &mut schedules {
                if !method.allows(schedule.kind) {
                    schedule.kind = method.kind();
                }
            }
            method
        });
        Self {
            name: given.name,
            enabled: given.enabled,
            method,
            paths: given.paths,
            excludes: given.excludes,
            schedules,
            retention: given.retention,
            image: given.image,
            hooks: given.hooks,
            on_connect: given.on_connect,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: i64,
    pub device_id: i64,
    #[serde(flatten)]
    pub settings: JobSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    #[error("the name must have 1 to 100 characters")]
    Name,
    #[error("a job needs 1 to 200 paths")]
    Paths,
    #[error("invalid path: {0}")]
    Path(#[from] PathError),
    #[error("at most 500 patterns of 1 to 1000 characters")]
    Excludes,
    #[error("at most 50 schedules, each with valid weekdays and a time of day")]
    Schedule,
    #[error("between its full backups a job makes either incremental or differential ones")]
    Method,
    #[error("retention values must be 1 to 100000")]
    Retention,
    #[error("an image job names one source, no paths or patterns, and makes full backups only")]
    Image,
    #[error("a hook is the plain name of a program in the hook folder of the device")]
    Hooks,
    #[error("a job of files can wait for one drive and pause 1 to 720 hours")]
    OnConnect,
}

impl JobSettings {
    pub fn validate(&self) -> Result<(), JobError> {
        let length = self.name.trim().chars().count();
        if !(1..=100).contains(&length) || self.name.chars().any(char::is_control) {
            return Err(JobError::Name);
        }
        match &self.image {
            Some(image) => {
                let schedules_full = self.schedules.iter().all(|s| s.kind == BackupKind::Full);
                let plain = self.paths.is_empty() && self.excludes.is_empty() && schedules_full;
                let disk = image.disk.as_ref().is_none_or(DiskId::is_valid);
                if !plain || !disk || !validate_image_path(&image.source) {
                    return Err(JobError::Image);
                }
            }
            None => {
                if !(1..=200).contains(&self.paths.len()) {
                    return Err(JobError::Paths);
                }
                self.paths.iter().try_for_each(|path| validate_path(path))?;
            }
        }
        let pattern_ok = |text: &String| (1..=1000).contains(&text.chars().count());
        if self.excludes.len() > 500 || !self.excludes.iter().all(pattern_ok) {
            return Err(JobError::Excludes);
        }
        let schedule_ok = |schedule: &Schedule| {
            let mut seen = [false; 7];
            !schedule.weekdays.is_empty()
                && schedule.minute < 24 * 60
                && schedule.weekdays.iter().all(|day| {
                    seen.get_mut(usize::from(*day))
                        .is_some_and(|slot| !std::mem::replace(slot, true))
                })
        };
        if self.schedules.len() > 50 || !self.schedules.iter().all(schedule_ok) {
            return Err(JobError::Schedule);
        }
        if !self.schedules.iter().all(|s| self.method.allows(s.kind)) {
            return Err(JobError::Method);
        }
        let kept = [self.retention.keep_last, self.retention.keep_days];
        if kept
            .into_iter()
            .flatten()
            .any(|value| !(1..=100_000).contains(&value))
        {
            return Err(JobError::Retention);
        }
        if let Some(hooks) = &self.hooks {
            let mut named = [&hooks.before, &hooks.after].into_iter().flatten();
            if !named.all(|name| is_hook_name(name)) {
                return Err(JobError::Hooks);
            }
        }
        if let Some(connect) = &self.on_connect {
            let named = (1..=200).contains(&connect.volume.chars().count())
                && !connect.volume.chars().any(char::is_control);
            if self.image.is_some() || !named || !(1..=720).contains(&connect.every_hours) {
                return Err(JobError::OnConnect);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Schedule,
    /// The admin ordered it.
    Manual,
    /// Somebody at the device started it. Its snapshot pushes no other one out of `keep_last`.
    Local,
    /// The drive of [`JobSettings::on_connect`] was connected.
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Succeeded,
    /// Finished and restorable, but some files could not be read.
    Warnings,
    Failed,
    Cancelled,
}

impl RunState {
    /// Whether the run left a snapshot that can be restored and built upon.
    pub fn has_snapshot(self) -> bool {
        matches!(self, Self::Succeeded | Self::Warnings)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunStats {
    pub files: u64,
    pub folders: u64,
    /// Plain size of every file in the snapshot.
    pub bytes: u64,
    /// Files read in this run, and their size.
    pub files_read: u64,
    pub bytes_read: u64,
    /// Plain bytes the server did not have yet.
    pub bytes_uploaded: u64,
    pub files_skipped: u64,
}

impl RunStats {
    /// The numbers come from a device. Above 2^53 neither SQLite's JSON nor a browser keeps them
    /// exact, and no real one is that large.
    pub fn limited(self) -> Self {
        let limited = |number: u64| number.min(1 << 53);
        Self {
            files: limited(self.files),
            folders: limited(self.folders),
            bytes: limited(self.bytes),
            files_read: limited(self.files_read),
            bytes_read: limited(self.bytes_read),
            bytes_uploaded: limited(self.bytes_uploaded),
            files_skipped: limited(self.files_skipped),
        }
    }
}

/// Something that could not be backed up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Warning {
    pub path: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

/// What a message says, for the web interface to say it in the language of the admin. The message
/// stays beside it, for a reason the interface does not know yet and for agents that give none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reason {
    /// One of [`crate::reason::REASONS`], see [`Reason::is_valid`].
    pub code: String,
    /// What the sentence is about: an exit code, the name of a program, what the system said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Reason {
    /// It comes from a device, so also a code nobody knows has to look like one: 1 to 60 small
    /// letters, digits and `_`. The server drops a reason that does not, and cuts the detail to
    /// [`MAX_MESSAGE_CHARS`].
    pub fn is_valid(&self) -> bool {
        let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
        (1..=60).contains(&self.code.len()) && self.code.bytes().all(plain)
    }
}

/// More are only counted, in `RunStats::files_skipped`.
pub const MAX_WARNINGS: usize = 1000;
/// Of a warning's or a run's message; the server cuts longer ones.
pub const MAX_MESSAGE_CHARS: usize = 1000;

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> JobSettings {
        JobSettings {
            name: "Documents".into(),
            enabled: true,
            method: Method::Incremental,
            paths: vec!["/home/me".into()],
            excludes: vec!["node_modules".into()],
            schedules: vec![Schedule {
                kind: BackupKind::Full,
                weekdays: vec![6],
                minute: 120,
            }],
            retention: Retention {
                keep_last: Some(10),
                keep_days: None,
            },
            image: None,
            hooks: None,
            on_connect: None,
        }
    }

    #[test]
    fn sensible_settings_pass_and_broken_ones_name_the_field() {
        assert_eq!(settings().validate(), Ok(()));
        let broken = |change: fn(&mut JobSettings)| {
            let mut settings = settings();
            change(&mut settings);
            settings.validate().unwrap_err()
        };
        assert_eq!(broken(|s| s.name = "  ".into()), JobError::Name);
        assert_eq!(broken(|s| s.paths.clear()), JobError::Paths);
        assert_eq!(
            broken(|s| s.paths = vec!["a".into()]),
            JobError::Path(PathError::Relative)
        );
        assert_eq!(
            broken(|s| s.excludes = vec![String::new()]),
            JobError::Excludes
        );
        assert_eq!(
            broken(|s| s.schedules[0].weekdays = vec![7]),
            JobError::Schedule
        );
        assert_eq!(
            broken(|s| s.schedules[0].weekdays = vec![1, 1]),
            JobError::Schedule
        );
        assert_eq!(broken(|s| s.schedules[0].minute = 1440), JobError::Schedule);
        assert_eq!(
            broken(|s| s.schedules[0].kind = BackupKind::Differential),
            JobError::Method
        );
        assert_eq!(
            broken(|s| s.retention.keep_last = Some(0)),
            JobError::Retention
        );
    }

    #[test]
    fn an_image_job_names_a_source_and_nothing_else() {
        let image = |source: &str| JobSettings {
            paths: Vec::new(),
            excludes: Vec::new(),
            image: Some(ImageSettings {
                source: source.into(),
                disk: None,
            }),
            ..settings()
        };
        assert_eq!(image("/dev/sdb").validate(), Ok(()));
        let broken = |change: fn(&mut JobSettings)| {
            let mut settings = image("/dev/sdb");
            change(&mut settings);
            settings.validate().unwrap_err()
        };
        assert_eq!(image("").validate(), Err(JobError::Image));
        assert_eq!(broken(|s| s.paths = vec!["/a".into()]), JobError::Image);
        assert_eq!(broken(|s| s.excludes = vec!["a".into()]), JobError::Image);
        assert_eq!(
            broken(|s| s.schedules[0].kind = BackupKind::Incremental),
            JobError::Image
        );
        // Files need paths, as before.
        let mut files = settings();
        files.paths.clear();
        assert_eq!(files.validate(), Err(JobError::Paths));
        // On the wire the field is only there when there is an image.
        let json = serde_json::to_value(image("/dev/sdb")).unwrap();
        assert_eq!(json["image"]["source"], "/dev/sdb");
        // A job from before there were disks, and one without, look the same.
        assert!(json["image"].get("disk").is_none());
        let mut disk = image("/dev/sdb");
        disk.image.as_mut().unwrap().disk = Some(DiskId {
            serial: String::new(),
            bytes: 1,
        });
        assert_eq!(disk.validate(), Err(JobError::Image));
        assert!(serde_json::to_value(settings())
            .unwrap()
            .get("image")
            .is_none());
    }

    #[test]
    fn a_hook_is_a_plain_name_and_never_a_path() {
        for good in ["dump.exe", "db-export_1.ps1", "a"] {
            assert!(is_hook_name(good), "{good}");
        }
        let long = "a".repeat(101);
        for bad in [
            "", "..", ".hidden", "a/b", "a\\b", "C:x", "a b", "a.", "ä", &long,
        ] {
            assert!(!is_hook_name(bad), "{bad}");
        }
        let mut job = settings();
        job.hooks = Some(Hooks {
            before: Some("dump.exe".into()),
            after: None,
        });
        assert_eq!(job.validate(), Ok(()));
        job.hooks = Some(Hooks {
            before: None,
            after: Some("../dump".into()),
        });
        assert_eq!(job.validate(), Err(JobError::Hooks));
        assert!(serde_json::to_value(settings())
            .unwrap()
            .get("hooks")
            .is_none());
    }

    #[test]
    fn a_job_from_before_there_was_a_method_gets_the_one_it_used() {
        let read = |kinds: &[&str]| {
            let schedules: Vec<_> = kinds
                .iter()
                .map(|kind| serde_json::json!({ "kind": kind, "weekdays": [0], "minute": 0 }))
                .collect();
            let job: Job = serde_json::from_value(serde_json::json!({
                "id": 1, "device_id": 1, "name": "x", "enabled": true, "paths": ["/a"],
                "excludes": [], "schedules": schedules, "retention": {},
            }))
            .unwrap();
            job.settings.validate().unwrap();
            let kinds: Vec<_> = job.settings.schedules.iter().map(|s| s.kind).collect();
            (job.settings.method, kinds)
        };
        use BackupKind::{Differential, Full, Incremental};
        assert_eq!(read(&[]), (Method::Incremental, vec![]));
        assert_eq!(
            read(&["full", "differential"]),
            (Method::Differential, vec![Full, Differential])
        );
        assert_eq!(
            read(&["differential", "incremental"]),
            (Method::Incremental, vec![Incremental, Incremental])
        );
    }

    #[test]
    fn a_drive_is_waited_for_by_jobs_of_files_only() {
        let with = |volume: &str, every_hours| JobSettings {
            on_connect: Some(OnConnect {
                volume: volume.into(),
                every_hours,
            }),
            ..settings()
        };
        assert_eq!(with("7a1b", 1).validate(), Ok(()));
        for wrong in [
            with("", 1),
            with("a\nb", 1),
            with("7a1b", 0),
            with("7a1b", 721),
        ] {
            assert_eq!(wrong.validate(), Err(JobError::OnConnect));
        }
        let old: JobSettings =
            serde_json::from_value(serde_json::to_value(settings()).unwrap()).unwrap();
        assert_eq!(old.on_connect, None);
    }

    #[test]
    fn a_reason_looks_like_one() {
        let coded = |code: &str| Reason {
            code: code.into(),
            detail: None,
        };
        assert!(crate::reason::REASONS
            .iter()
            .all(|code| coded(code).is_valid()));
        assert!(!coded("").is_valid() && !coded("A b").is_valid());
    }
}
