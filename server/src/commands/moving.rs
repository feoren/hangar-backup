//! Moving to a new computer: its jobs begin as copies of those of the old one, and the files of the
//! newest backups are restored there (ADR 0007).

use std::collections::{HashMap, HashSet};

use hangar_backup_protocol::agent::{
    Action, CommandResult, Existing, Platform, RestoreOrder, RestoreTarget, FEATURE_DRIVES,
    FEATURE_MOVED,
};
use hangar_backup_protocol::ease::{MoveAnswer, MoveRequest, MovedFolder};
use hangar_backup_protocol::{fold_case, rest_below, validate_path, JobSettings};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::trials::newest;
use super::{is_path_of, Commands, Part};
use crate::devices::has_feature;
use crate::jobs::{
    check_features, current, disk_of, insert, raise_revision, require_access, switch_on, JobsError,
};
use crate::names::parse;
use crate::person::Person;
use crate::restores::RestoreError;
use crate::store::{Case, Store, StoreError};

/// As many restores as may wait for one device.
const MAX_JOBS: usize = super::MAX_RESTORES;

/// What a backup has of the two folders of a move.
#[derive(Clone, Copy, Default)]
struct Has {
    from: bool,
    to: bool,
}

/// A move that was made, for when its request comes again.
#[derive(Serialize, Deserialize)]
struct Made {
    from: i64,
    request: MoveRequest,
    answer: MoveAnswer,
}

/// How far a move got.
enum Attempt {
    Done(MoveAnswer),
    /// Nothing is made yet: what these backups have in the folders is not known.
    LookInto {
        snapshots: Vec<i64>,
        platform: Platform,
    },
}

impl Commands {
    /// Copies jobs to another device and orders their restores there, all of it or nothing. A
    /// request with an id that was answered before makes nothing: a browser sends one again by
    /// itself when the line breaks.
    pub async fn move_jobs(
        &self,
        store: &Store,
        from: i64,
        request: MoveRequest,
        now_ms: i64,
    ) -> Result<MoveAnswer, RestoreError> {
        if !is_request_id(&request.request_id) {
            return Err(JobsError::Move.into());
        }
        // A backup does not change, so each is looked into once.
        let mut known = HashMap::new();
        loop {
            let (snapshots, platform) = match self.try_move(from, &request, &known, now_ms).await? {
                Attempt::Done(answer) => return Ok(answer),
                Attempt::LookInto {
                    snapshots,
                    platform,
                } => (snapshots, platform),
            };
            // Reading long lists takes a while, and nobody can write to the database during a move.
            for snapshot in snapshots {
                let has = match &request.folder {
                    Some(folder) => look_into(store, snapshot, folder, platform).await?,
                    None => Has::default(),
                };
                known.insert(snapshot, has);
            }
        }
    }

    async fn try_move(
        &self,
        from: i64,
        request: &MoveRequest,
        known: &HashMap<i64, Has>,
        now_ms: i64,
    ) -> Result<Attempt, JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(answer) = self.made_before(&mut tx, from, request).await? {
            return Ok(Attempt::Done(answer));
        }
        let (mut platforms, mut features) = (Vec::new(), String::new());
        for device in [from, request.to_device] {
            let row: Option<(String, String)> =
                sqlx::query_as("SELECT platform, features FROM devices WHERE id = ?")
                    .bind(device)
                    .fetch_optional(&mut *tx)
                    .await?;
            let (platform, named) = row.ok_or(JobsError::Unknown)?;
            platforms.push(parse::<Platform>(&platform)?);
            // The one that writes the files is the last.
            features = named;
        }
        let platform = platforms[0];
        let twice = |jobs: &[i64]| jobs.iter().collect::<HashSet<_>>().len() != jobs.len();
        if from == request.to_device
            || platform != platforms[1]
            || !(1..=MAX_JOBS).contains(&request.jobs.len())
            || twice(&request.jobs)
        {
            return Err(JobsError::Move);
        }
        if let Some(folder) = &request.folder {
            let fits = |path: &str| validate_path(path).is_ok() && is_path_of(platform, path);
            // One in the other would put two files of the backup in one place, or leave open what
            // of the new folder is the old one.
            if !fits(&folder.from)
                || !fits(&folder.to)
                || meet_in_any_case(&folder.from, &folder.to, platform)
            {
                return Err(JobsError::Move);
            }
        }
        let mut answer = MoveAnswer {
            jobs: Vec::new(),
            restores: Vec::new(),
        };
        let (mut unknown, mut all) = (Vec::new(), Has::default());
        for &job in &request.jobs {
            let (device, mut settings) = match current(&mut tx, job).await {
                Err(JobsError::Unknown) => return Err(JobsError::Move),
                found => found?,
            };
            if device != from {
                return Err(JobsError::Move);
            }
            // Without it the job still has its schedule.
            if !has_feature(&features, FEATURE_DRIVES) {
                settings.on_connect = None;
            }
            require_access(&mut tx, request.to_device).await?;
            check_features(&mut tx, request.to_device, &settings).await?;
            let snapshot = match request.restore && settings.image.is_none() {
                true => newest(&mut tx, job).await?,
                false => None,
            };
            let mut target = RestoreTarget::Original;
            if let Some(folder) = &request.folder {
                if let Some(snapshot) = snapshot {
                    // The whole backup comes back, also what the job has not named since.
                    let has = known.get(&snapshot).copied().unwrap_or_else(|| {
                        unknown.push(snapshot);
                        Has::default()
                    });
                    let mut paths = settings.paths.iter();
                    let from = has.from || paths.any(|path| meet(path, &folder.from, platform));
                    all.from |= from;
                    all.to |= has.to;
                    if from {
                        // An older agent could not read the order.
                        if !has_feature(&features, FEATURE_MOVED) {
                            return Err(JobsError::Unsupported);
                        }
                        target = RestoreTarget::Moved {
                            from: folder.from.clone(),
                            to: folder.to.clone(),
                        };
                    }
                }
                rewrite(&mut settings.paths, folder, platform);
                rewrite(&mut settings.excludes, folder, platform);
                settings.validate().map_err(|_| JobsError::Move)?;
            }
            if snapshot.is_some() {
                if let Some((id, command)) =
                    moved_before(&mut tx, request.to_device, job, &settings).await?
                {
                    answer.jobs.push(id);
                    answer.restores.push(command);
                    continue;
                }
            }
            let wanted = settings.enabled;
            // The disk it names is one of the old computer. Turned on once that is in the new one.
            settings.enabled = wanted && snapshot.is_none() && disk_of(&settings).is_none();
            let id = insert(&mut tx, request.to_device, &settings, now_ms).await?;
            answer.jobs.push(id);
            let Some(snapshot_id) = snapshot else {
                continue;
            };
            let action = Action::Restore(RestoreOrder {
                snapshot_id,
                paths: Vec::new(),
                target,
                existing: Existing::Keep,
                platform,
                same_device: false,
                copy_suffix: None,
                no_links: false,
            });
            let command = self
                .order(&mut tx, Person::Admin, request.to_device, &action, now_ms)
                .await?;
            answer.restores.push(command.id);
            sqlx::query(
                "INSERT INTO held_jobs (job_id, command_id, state, from_job) VALUES (?, ?, ?, ?)",
            )
            .bind(id)
            .bind(command.id)
            .bind(match wanted {
                true => "restoring",
                // One that was off stays off.
                false => "restoring_off",
            })
            .bind(job)
            .execute(&mut *tx)
            .await?;
        }
        if !unknown.is_empty() {
            return Ok(Attempt::LookInto {
                snapshots: unknown,
                platform,
            });
        }
        // What is there stays, so of two files that go to one place the second would be missing.
        if all.from && all.to {
            return Err(JobsError::Move);
        }
        raise_revision(&mut tx, request.to_device).await?;
        let made = Made {
            from,
            request: request.clone(),
            answer,
        };
        self.keep_move(&mut tx, &made, now_ms).await?;
        tx.commit().await?;
        Ok(Attempt::Done(made.answer))
    }

    async fn made_before(
        &self,
        tx: &mut SqliteConnection,
        from: i64,
        request: &MoveRequest,
    ) -> Result<Option<MoveAnswer>, JobsError> {
        let row: Option<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT id, sealed FROM moves WHERE request_id = ?")
                .bind(&request.request_id)
                .fetch_optional(tx)
                .await?;
        let Some((id, sealed)) = row else {
            return Ok(None);
        };
        let made: Made = self.unlock(Part::Move, id, &sealed)?;
        match made.from == from && made.request == *request {
            true => Ok(Some(made.answer)),
            false => Err(JobsError::RequestUsed),
        }
    }

    async fn keep_move(
        &self,
        tx: &mut SqliteConnection,
        made: &Made,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        // The id is part of the encryption, so the row comes first.
        let id = sqlx::query("INSERT INTO moves (request_id, made_ms, sealed) VALUES (?, ?, x'')")
            .bind(&made.request.request_id)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?
            .last_insert_rowid();
        sqlx::query("UPDATE moves SET sealed = ? WHERE id = ?")
            .bind(self.lock(Part::Move, id, made)?)
            .bind(id)
            .execute(tx)
            .await?;
        Ok(())
    }

    /// Turns on the jobs that waited for a restore. Without all of its files they stay off: a backup
    /// of a half filled folder would push the good ones out.
    pub(super) async fn restore_over(
        &self,
        tx: &mut SqliteConnection,
        command: i64,
        result: &CommandResult,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        sqlx::query("DELETE FROM held_jobs WHERE command_id = ? AND state = 'restoring_off'")
            .bind(command)
            .execute(&mut *tx)
            .await?;
        if !matches!(result, CommandResult::Restored { failed: 0, .. }) {
            sqlx::query("UPDATE held_jobs SET state = 'restore_failed' WHERE command_id = ?")
                .bind(command)
                .execute(tx)
                .await?;
            return Ok(());
        }
        let jobs: Vec<i64> =
            sqlx::query_scalar("DELETE FROM held_jobs WHERE command_id = ? RETURNING job_id")
                .bind(command)
                .fetch_all(&mut *tx)
                .await?;
        for job in jobs {
            switch_on(tx, job, now_ms).await?;
        }
        Ok(())
    }
}

fn is_request_id(id: &str) -> bool {
    (16..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

async fn look_into(
    store: &Store,
    snapshot: i64,
    folder: &MovedFolder,
    platform: Platform,
) -> Result<Has, StoreError> {
    // The agent renames by exact names everywhere but on Windows, and a Mac may still take two
    // spellings for one folder.
    let (from, to) = match platform {
        Platform::Windows => (Case::Any, Case::Any),
        Platform::Macos => (Case::Exact, Case::Any),
        Platform::Linux => (Case::Exact, Case::Exact),
    };
    let sought = [(folder.from.as_str(), from), (folder.to.as_str(), to)];
    match store.holds(snapshot, sought).await {
        Ok([from, to]) => Ok(Has { from, to }),
        // Deleted in this moment: the next round takes another one.
        Err(StoreError::NoSnapshot(_)) => Ok(Has::default()),
        Err(error) => Err(error),
    }
}

/// The copy and its restore that the same move made before, as long as that is not over: the answer may
/// have been lost, and the admin sends it again.
async fn moved_before(
    tx: &mut SqliteConnection,
    device: i64,
    job: i64,
    settings: &JobSettings,
) -> Result<Option<(i64, i64)>, JobsError> {
    let copies: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT job_id, command_id FROM held_jobs JOIN jobs ON jobs.id = job_id
         WHERE from_job = ? AND device_id = ? AND state IN ('restoring', 'restoring_off')
         ORDER BY job_id",
    )
    .bind(job)
    .bind(device)
    .fetch_all(&mut *tx)
    .await?;
    for (copy, command) in copies {
        let (_, there) = current(tx, copy).await?;
        if there.name == settings.name && there.paths == settings.paths {
            return Ok(Some((copy, command)));
        }
    }
    Ok(None)
}

/// Whether two folders are one, or one lies in the other.
fn meet(one: &str, other: &str, platform: Platform) -> bool {
    rest_of(one, other, platform).is_some() || rest_of(other, one, platform).is_some()
}

/// The same where names that differ only in their case may be one: a Mac tells them apart or not as its
/// disk was set up.
fn meet_in_any_case(one: &str, other: &str, platform: Platform) -> bool {
    match platform {
        Platform::Macos => meet(&fold_case(one), &fold_case(other), platform),
        Platform::Windows | Platform::Linux => meet(one, other, platform),
    }
}

/// What lies in or below `from` lies in or below `to` afterwards; nothing is named twice.
fn rewrite(paths: &mut Vec<String>, folder: &MovedFolder, platform: Platform) {
    let mut seen = HashSet::new();
    *paths = std::mem::take(paths)
        .into_iter()
        .map(|path| moved(&path, folder, platform).unwrap_or(path))
        .filter(|path| seen.insert(path.clone()))
        .collect();
}

fn moved(path: &str, folder: &MovedFolder, platform: Platform) -> Option<String> {
    let rest = rest_of(path, &folder.from, platform)?;
    if rest.is_empty() {
        return Some(folder.to.clone());
    }
    Some(format!("{}/{rest}", folder.to.trim_end_matches('/')))
}

/// What of `path` lies below `folder`, by whole names; empty for the folder itself. Windows does not
/// tell upper and lower case apart, and in a pattern both slashes are the same there.
fn rest_of(path: &str, folder: &str, platform: Platform) -> Option<String> {
    let path = match platform {
        Platform::Windows => path.replace('\\', "/"),
        Platform::Macos | Platform::Linux => path.to_owned(),
    };
    rest_below(path.trim_end_matches('/'), folder, platform).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(from: &str, to: &str, platform: Platform, paths: &[&str]) -> Vec<String> {
        let folder = MovedFolder {
            from: from.into(),
            to: to.into(),
        };
        let mut paths = paths.iter().map(|path| (*path).to_owned()).collect();
        rewrite(&mut paths, &folder, platform);
        paths
    }

    #[test]
    fn only_whole_names_are_rewritten() {
        let linux = |paths: &[&str]| told("/home/me", "/home/you", Platform::Linux, paths);
        assert_eq!(
            linux(&["/home/me", "/home/me/a", "/home/mes", "/home/Me/a", "/home"]),
            [
                "/home/you",
                "/home/you/a",
                "/home/mes",
                "/home/Me/a",
                "/home"
            ]
        );
        assert_eq!(
            linux(&["/home/me/*.tmp", "node_modules", "**/me/x"]),
            ["/home/you/*.tmp", "node_modules", "**/me/x"]
        );
        assert_eq!(linux(&["/home/me/a", "/home/you/a"]), ["/home/you/a"]);
    }

    #[test]
    fn windows_knows_neither_case_nor_one_slash() {
        let windows = |paths: &[&str]| told("C:/Users/Me", "D:/You", Platform::Windows, paths);
        assert_eq!(
            windows(&[
                "c:/users/ME/Docs",
                r"C:\Users\Me\*.tmp",
                "C:/Users/Mean",
                r"a\b"
            ]),
            ["D:/You/Docs", "D:/You/*.tmp", "C:/Users/Mean", r"a\b"]
        );
    }

    #[test]
    fn whole_drives_and_shares_can_move() {
        assert_eq!(
            told("D:", "E:", Platform::Windows, &["D:", "D:/a", "C:"]),
            ["E:", "E:/a", "C:"]
        );
        let share = told(
            "//nas/x",
            "//new/y/z",
            Platform::Windows,
            &["//NAS/x/a", "C:/x"],
        );
        assert_eq!(share, ["//new/y/z/a", "C:/x"]);
    }

    #[test]
    fn a_folder_meets_what_lies_in_it_and_around_it() {
        let meets = |path: &str| meet(path, "/home/me", Platform::Linux);
        assert!(meets("/") && meets("/home") && meets("/home/me") && meets("/home/me/a"));
        assert!(!meets("/home/mes") && !meets("/data"));
        assert!(meet("C:/Users/Me", "c:/users/me", Platform::Windows));
        assert!(meet_in_any_case(
            "/Users/Me/a",
            "/users/me",
            Platform::Macos
        ));
        assert!(!meet_in_any_case("/home/Me", "/home/me", Platform::Linux));
    }
}
