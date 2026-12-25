//! What devices are asked to do, and what they answered. Both name files, so they are encrypted in
//! the database.

mod measuring;
mod moving;
mod proofs;
mod rescue;
mod suggestions;
pub(crate) mod trials;
mod updates;

use proofs::Proofs;
use rescue::StickResult;
pub(crate) use rescue::StickRows;

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::admin::{
    CommandStatus, ImageRestoreRequest, Restore, RestoreRequest, WaitingRun,
};
use hangar_backup_protocol::agent::{
    Action, BrowseEntry, Command, CommandResult, CoverPage, Existing, ImageRestoreOrder, Platform,
    RestoreOrder, RestoreTarget, FEATURE_DISKS, FEATURE_FOLDERS, FEATURE_HOOKS, FEATURE_IMAGE,
    FEATURE_KEEP_BOTH, FEATURE_MEASURE, FEATURE_MOVED, FEATURE_NO_LINKS, FEATURE_TRIAL,
    FEATURE_UPDATE, MAX_BROWSE_ENTRIES, MAX_RESTORE_PATHS,
};
use hangar_backup_protocol::copy::{copy_suffix, is_copy_label, is_copy_suffix};
use hangar_backup_protocol::disk::DiskList;
use hangar_backup_protocol::image::validate_image_path;
use hangar_backup_protocol::measure::MeasureRequest;
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::proof::ReadTicket;
use hangar_backup_protocol::{
    is_hook_name, reason, rest_below, validate_path, BackupKind, Entry, JobSettings, Reason,
    RunState, MAX_PATH_BYTES,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::{mpsc, oneshot};

use crate::activity::{device_name, note};
use crate::clock::now_ms;
use crate::devices::{has_feature, is_paused};
use crate::jobs::{current, disk_of, is_being_filled, require_access, JobsError};
use crate::names::{from_json, parse, to_json};
use crate::person::{in_scope, Person};
use crate::store::{is_over_quota, shortened, sound, Report, Seal};

/// An order nobody took for so long is withdrawn: a device that comes back after weeks should not
/// start what somebody wanted then. One the device works on lives as long as the device says so.
pub const COMMAND_LIFE_MS: i64 = 24 * 60 * 60 * 1000;
/// Answered commands stay this long for the interface to ask about.
const ANSWER_LIFE_MS: i64 = 7 * COMMAND_LIFE_MS;
/// Open orders to restore per device, those of the admin and those of each member.
const MAX_RESTORES: usize = 50;
const MAX_RESTORES_OF_MEMBER: usize = 10;
/// Orders to restore of one member in [`HOUR_MS`], for all devices and also those withdrawn since: an
/// order may be large, and each is kept for [`ANSWER_LIFE_MS`].
const MAX_RESTORES_PER_HOUR: i64 = 30;
const HOUR_MS: i64 = 60 * 60 * 1000;
/// Handed out with one poll.
const MAX_HANDED_OUT: usize = 100;
/// Of a sealed action or result. Larger ones never get in.
const MAX_SEALED_BYTES: usize = 128 * 1024 * 1024;

/// Of the seal of this module.
pub(crate) const PURPOSE: &str = "command";
/// Of the list of restores.
const MAX_LISTED_RESTORES: u32 = 20;
/// The word in the name of a copy when the request has none.
const DEFAULT_COPY_LABEL: &str = "restored";
/// How far a clock may be from UTC.
const MAX_OFFSET_MINUTES: i32 = 14 * 60;

/// In a query on `commands`: whether the person whose [`Person::member_id`] is bound as `$who` may
/// know of an order. A member knows only those they gave, while both devices are still given to them.
macro_rules! is_own {
    ($who:literal) => {
        concat!(
            "(",
            $who,
            " IS NULL OR (commands.ordered_by = ",
            $who,
            " AND ",
            in_scope!("commands.device_id", $who),
            " AND (snapshot_id IS NULL OR snapshot_id IN (SELECT id FROM runs WHERE ",
            in_scope!("device_id", $who),
            "))))"
        )
    };
}

/// The restore a device was asked for.
pub enum Opened {
    Files(RestoreOrder),
    Image(ImageRestoreOrder),
    /// A trial: these files and nothing else, which whoever asks has shown to have.
    Trial(Vec<Entry>),
}

pub struct Commands {
    pool: SqlitePool,
    seal: Seal,
    browses: Mutex<Browses>,
    proofs: Proofs,
}

/// The folders somebody looks into right now. Only in memory: the lists name files, and nobody
/// needs one after its request.
#[derive(Default)]
struct Browses {
    last: i64,
    open: BTreeMap<i64, OpenBrowse>,
}

struct OpenBrowse {
    device: i64,
    question: Question,
    sender: oneshot::Sender<CommandResult>,
}

/// What a device is asked while somebody waits for the answer.
enum Question {
    Folder(Option<String>),
    /// The programs in its hook folder.
    Hooks,
    /// Its disks and their partitions.
    Disks,
    /// The usual folders and the drives, in the form of its platform.
    Folders(Platform),
    Measure(Box<MeasureRequest>),
    /// What lies at `path`, which comes in pages before the answer.
    Cover {
        path: String,
        pages: mpsc::Sender<CoverPage>,
    },
}

impl Question {
    fn action(&self) -> Action {
        match self {
            Self::Folder(path) => Action::Browse { path: path.clone() },
            Self::Hooks => Action::ListHooks,
            Self::Disks => Action::ListDisks,
            Self::Folders(_) => Action::ListFolders,
            Self::Measure(request) => Action::Measure {
                request: (**request).clone(),
            },
            Self::Cover { path, .. } => Action::Cover { path: path.clone() },
        }
    }
}

/// A question to a device, withdrawn when this is dropped.
pub struct Browsing<'a> {
    commands: &'a Commands,
    id: i64,
    answer: oneshot::Receiver<CommandResult>,
}

impl Browsing<'_> {
    pub async fn answer(&mut self) -> Option<CommandResult> {
        (&mut self.answer).await.ok()
    }
}

impl Drop for Browsing<'_> {
    fn drop(&mut self) {
        self.commands.browses().open.remove(&self.id);
    }
}

#[derive(sqlx::FromRow)]
struct RestoreRow {
    id: i64,
    snapshot_id: i64,
    job_name: String,
    started_ms: i64,
    device_id: i64,
    device_name: String,
    created_ms: i64,
    result: Option<Vec<u8>>,
    rescue: bool,
}

/// What a sealed text in the database is. Part of the encryption, so none can take the place of
/// another one.
#[derive(Clone, Copy)]
enum Part {
    Action,
    Result,
    /// How the last trial of a job went; of the job and not of a command.
    Trial,
    /// A move and its answer.
    Move,
    /// What a device said is worth a backup, and what of it is hidden; both of the device.
    Folders,
    Hidden,
}

impl Part {
    fn context(self, id: i64) -> Vec<u8> {
        let part = match self {
            Self::Action => b'a',
            Self::Result => b'r',
            Self::Trial => b't',
            Self::Move => b'm',
            Self::Folders => b'f',
            Self::Hidden => b'h',
        };
        [&[part], id.to_be_bytes().as_slice()].concat()
    }
}

fn locked(seal: &Seal, part: Part, id: i64, value: &impl Serialize) -> Result<Vec<u8>, JobsError> {
    let plain = to_json(value)?;
    Ok(seal.seal(&part.context(id), plain.as_bytes())?)
}

/// A command and who gave it.
struct Ordered {
    command: Command,
    by: Person,
}

/// What was found for a poll.
pub struct Found {
    device: i64,
    working: Vec<i64>,
    features: String,
    commands: Vec<Ordered>,
    /// What the agent could not read.
    refused: Vec<Command>,
}

impl Commands {
    pub fn new(pool: SqlitePool, seal: Seal) -> Self {
        Self {
            pool,
            seal,
            browses: Mutex::default(),
            proofs: Proofs::default(),
        }
    }

    fn lock(&self, part: Part, id: i64, value: &impl Serialize) -> Result<Vec<u8>, JobsError> {
        locked(&self.seal, part, id, value)
    }

    fn unlock<T: DeserializeOwned>(
        &self,
        part: Part,
        id: i64,
        sealed: &[u8],
    ) -> Result<T, JobsError> {
        self.seal
            .open(&part.context(id), sealed, MAX_SEALED_BYTES)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .ok_or(JobsError::Damaged(id))
    }

    /// Orders a run. The same order still waiting for the device counts for this one.
    pub async fn order_run(
        &self,
        job: i64,
        kind: BackupKind,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (device, settings) = current(&mut tx, job).await?;
        if !settings.method.allows(kind) || (settings.image.is_some() && kind != BackupKind::Full) {
            return Err(JobsError::Method);
        }
        if is_paused(&mut tx, device, now_ms).await? {
            return Err(JobsError::Paused);
        }
        if is_over_quota(&mut tx, device).await? {
            return Err(JobsError::Quota);
        }
        if is_being_filled(&mut tx, job).await? {
            return Err(JobsError::RestoringFiles);
        }
        let running: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE job_id = ? AND state = 'running')",
        )
        .bind(job)
        .fetch_one(&mut *tx)
        .await?;
        if running {
            return Err(JobsError::Running);
        }
        let action = Action::RunJob { job_id: job, kind };
        let status = self
            .order(&mut tx, Person::Admin, device, &action, now_ms)
            .await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Orders a restore for the admin, see [`Commands::order_restore_as`].
    pub async fn order_restore(
        &self,
        snapshot: i64,
        request: RestoreRequest,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        self.order_restore_as(Person::Admin, snapshot, request, now_ms)
            .await
    }

    /// Orders a restore, to the device the snapshot is from or to another one. A member restores only
    /// to the first and only to certain places there, see [`is_open_to_members`].
    pub async fn order_restore_as(
        &self,
        who: Person,
        snapshot: i64,
        request: RestoreRequest,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        if request.paths.len() > MAX_RESTORE_PATHS {
            return Err(JobsError::Paths);
        }
        for path in &request.paths {
            validate_path(path).map_err(|_| JobsError::Paths)?;
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let source: Option<(i64, String, bool)> = sqlx::query_as(concat!(
            "SELECT runs.device_id, platform, json_type(settings, '$.image') IS NOT NULL
             FROM runs JOIN devices ON devices.id = runs.device_id JOIN jobs ON jobs.id = job_id
             WHERE runs.id = ?1 AND has_snapshot = 1 AND ",
            in_scope!("runs.device_id", "?2")
        ))
        .bind(snapshot)
        .bind(who.member_id())
        .fetch_optional(&mut *tx)
        .await?;
        let (source, platform, image) = source.ok_or(JobsError::Unknown)?;
        if image {
            return Err(JobsError::IsImage);
        }
        let platform: Platform = parse(&platform)?;
        let device = request.device_id.unwrap_or(source);
        let target: Option<(String, String)> = sqlx::query_as(concat!(
            "SELECT platform, features FROM devices WHERE id = ?1 AND ",
            in_scope!("id", "?2")
        ))
        .bind(device)
        .bind(who.member_id())
        .fetch_optional(&mut *tx)
        .await?;
        let (target, features) = target.ok_or(JobsError::Unknown)?;
        require_access(&mut tx, device).await?;
        let target: Platform = parse(&target)?;
        let copy_suffix = match request.existing {
            Existing::KeepBoth => {
                // An older agent could not read the order, and so no other one in the same poll.
                if !has_feature(&features, FEATURE_KEEP_BOTH) {
                    return Err(JobsError::Unsupported);
                }
                Some(suffix_for(&request, now_ms)?)
            }
            Existing::Keep | Existing::Overwrite => None,
        };
        match &request.target {
            // `/home/me` is no place on Windows.
            RestoreTarget::Original if target != platform => return Err(JobsError::Platform),
            RestoreTarget::Original => {}
            RestoreTarget::Folder { path } => {
                if validate_path(path).is_err() || !is_path_of(target, path) {
                    return Err(JobsError::Target);
                }
            }
            // Only the move of a whole device makes it, after checks of its own.
            RestoreTarget::Moved { .. } => return Err(JobsError::Target),
        }
        let order = RestoreOrder {
            snapshot_id: snapshot,
            paths: request.paths,
            target: request.target,
            existing: request.existing,
            platform,
            same_device: device == source,
            copy_suffix,
            // Somebody else may have laid a link in the way, and the agent may write everywhere.
            no_links: who != Person::Admin,
        };
        if who != Person::Admin {
            if !is_open_to_members(&mut tx, device, target, &order).await? {
                return Err(JobsError::Target);
            }
            if !has_feature(&features, FEATURE_NO_LINKS) {
                return Err(JobsError::Unsupported);
            }
        }
        let action = Action::Restore(order);
        let status = self.order(&mut tx, who, device, &action, now_ms).await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Orders the image of a snapshot to be written to a file or a device, on the device it came
    /// from or on another one. The target is the admin's choice and goes to the agent as it is; the
    /// agent decides what it may write there.
    pub async fn order_image_restore(
        &self,
        snapshot: i64,
        request: ImageRestoreRequest,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        if !validate_image_path(&request.target) || !request.is_consistent() {
            return Err(JobsError::Target);
        }
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let source: Option<(i64, bool)> = sqlx::query_as(
            "SELECT runs.device_id, json_type(settings, '$.image') IS NOT NULL
             FROM runs JOIN jobs ON jobs.id = job_id
             WHERE runs.id = ? AND has_snapshot = 1",
        )
        .bind(snapshot)
        .fetch_optional(&mut *tx)
        .await?;
        let (source, image) = source.ok_or(JobsError::Unknown)?;
        if !image {
            return Err(JobsError::NotImage);
        }
        let device = request.device_id.unwrap_or(source);
        require_access(&mut tx, device).await?;
        let device_row: Option<(String, String)> =
            sqlx::query_as("SELECT platform, features FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *tx)
                .await?;
        let (platform, features) = device_row.ok_or(JobsError::Unknown)?;
        if !has_feature(&features, FEATURE_IMAGE)
            || (request.disk.is_some() && !has_feature(&features, FEATURE_DISKS))
        {
            return Err(JobsError::Unsupported);
        }
        // Writing to what a backup reads at this moment would destroy that backup. The agent checks
        // by what the name leads to; this is for the names alone, and on Windows letters and
        // slashes do not tell names apart.
        let sources: Vec<String> = sqlx::query_scalar(
            "SELECT settings
             FROM runs JOIN jobs ON jobs.id = job_id
             WHERE runs.device_id = ? AND state = 'running'
               AND json_type(settings, '$.image') IS NOT NULL",
        )
        .bind(device)
        .fetch_all(&mut *tx)
        .await?;
        let windows = platform == "windows";
        let same = |path: &str| match windows {
            true => path.replace('\\', "/").to_lowercase(),
            false => path.to_owned(),
        };
        let wanted = same(&request.target);
        for settings in &sources {
            let settings: JobSettings = from_json(settings)?;
            // A disk can have another name by now, and is still the same one.
            let same_disk = request.disk.is_some() && disk_of(&settings) == request.disk.as_ref();
            let source = settings.image.map(|image| same(&image.source));
            if same_disk || source.as_ref() == Some(&wanted) {
                return Err(JobsError::InUse);
            }
        }
        let action = Action::RestoreImage(ImageRestoreOrder {
            snapshot_id: snapshot,
            target: request.target,
            overwrite: request.overwrite,
            disk: request.disk,
        });
        let status = self
            .order(&mut tx, Person::Admin, device, &action, now_ms)
            .await?;
        tx.commit().await?;
        Ok(status)
    }

    /// Asks a device what lies in a folder. The order is gone once nobody holds it any more.
    pub async fn order_browse(
        &self,
        device: i64,
        path: Option<String>,
        now_ms: i64,
    ) -> Result<Browsing<'_>, JobsError> {
        let mut connection = self.pool.acquire().await?;
        require_access(&mut connection, device).await?;
        let platform: Option<String> =
            sqlx::query_scalar("SELECT platform FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *connection)
                .await?;
        drop(connection);
        let platform = parse(&platform.ok_or(JobsError::Unknown)?)?;
        let fits = |path: &String| validate_path(path).is_ok() && is_path_of(platform, path);
        if !path.as_ref().is_none_or(fits) {
            return Err(JobsError::Folder);
        }
        Ok(self.ask(device, Question::Folder(path), now_ms))
    }

    /// Asks a device which programs lie in its hook folder, as [`Commands::order_browse`].
    pub async fn order_hooks(&self, device: i64, now_ms: i64) -> Result<Browsing<'_>, JobsError> {
        self.require_feature(device, FEATURE_HOOKS).await?;
        Ok(self.ask(device, Question::Hooks, now_ms))
    }

    /// Asks a device for its disks, as [`Commands::order_browse`].
    pub async fn order_disks(&self, device: i64, now_ms: i64) -> Result<Browsing<'_>, JobsError> {
        let mut connection = self.pool.acquire().await?;
        require_access(&mut connection, device).await?;
        drop(connection);
        self.require_feature(device, FEATURE_DISKS).await?;
        Ok(self.ask(device, Question::Disks, now_ms))
    }

    async fn require_feature(&self, device: i64, feature: &str) -> Result<(), JobsError> {
        let features: Option<String> =
            sqlx::query_scalar("SELECT features FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&self.pool)
                .await?;
        has_feature(&features.ok_or(JobsError::Unknown)?, feature)
            .then_some(())
            .ok_or(JobsError::Unsupported)
    }

    fn ask(&self, device: i64, question: Question, now_ms: i64) -> Browsing<'_> {
        let (sender, answer) = oneshot::channel();
        let mut browses = self.browses();
        // Below zero, where the database has none, and never one from before a restart.
        let id = browses.last.saturating_sub(1).min(-now_ms);
        browses.last = id;
        browses.open.insert(
            id,
            OpenBrowse {
                device,
                question,
                sender,
            },
        );
        Browsing {
            commands: self,
            id,
            answer,
        }
    }

    fn browses(&self) -> MutexGuard<'_, Browses> {
        // Every change is a single step, so a panic leaves nothing half done.
        self.browses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer_browse(&self, device: i64, id: i64, result: CommandResult) -> Result<(), JobsError> {
        let mut browses = self.browses();
        let asked = browses.open.get(&id).filter(|open| open.device == device);
        let question = &asked.ok_or(JobsError::Unknown)?.question;
        let result = match (question, result) {
            (Question::Folder(path), CommandResult::Browsed { entries, more }) => {
                listed(path.as_deref(), entries, more)
            }
            (Question::Hooks, CommandResult::Browsed { entries, more }) => {
                hooks(entries, more).ok_or(JobsError::Answer)?
            }
            (Question::Folders(platform), CommandResult::Folders { folders, drives }) => {
                suggestions::sound(*platform, folders, drives)
            }
            (Question::Disks, CommandResult::Disks { disks }) => {
                let list = DiskList { disks };
                if !list.is_valid() {
                    return Err(JobsError::Answer);
                }
                CommandResult::Disks { disks: list.disks }
            }
            (Question::Measure(request), CommandResult::Measured { answer }) => {
                let answer = measuring::sound(request, answer).ok_or(JobsError::Answer)?;
                CommandResult::Measured { answer }
            }
            (Question::Cover { .. }, result @ CommandResult::Covered { .. }) => result,
            (_, result @ CommandResult::Failed { .. }) => result,
            _ => return Err(JobsError::Answer),
        };
        if let Some(open) = browses.open.remove(&id) {
            // Whoever asked may have gone in this moment.
            let _ = open.sender.send(result);
        }
        Ok(())
    }

    /// The backups ordered on the devices of a person that have not begun, whoever ordered them.
    pub async fn waiting(&self, who: Person) -> Result<Vec<WaitingRun>, JobsError> {
        let rows: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(concat!(
            "SELECT id, action, sign_ms IS NOT NULL FROM commands
             WHERE result IS NULL AND snapshot_id IS NULL AND ",
            in_scope!("device_id", "?1"),
            " ORDER BY id"
        ))
        .bind(who.member_id())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(id, action, taken)| {
                // [`Commands::tidy`] ends one that cannot be read.
                match self.unlock(Part::Action, id, &action).ok()? {
                    Action::RunJob { job_id, kind } => Some(WaitingRun {
                        command_id: id,
                        job_id,
                        kind,
                        taken,
                    }),
                    Action::Restore(_)
                    | Action::RestoreImage(_)
                    | Action::TryRestore { .. }
                    | Action::Browse { .. }
                    | Action::ListDisks
                    | Action::ListHooks
                    | Action::ListFolders
                    | Action::Measure { .. }
                    | Action::Cover { .. }
                    | Action::UpdateAgent { .. } => None,
                }
            })
            .collect())
    }

    /// The newest restores a person may know of, open or answered.
    pub async fn restores(&self, who: Person) -> Result<Vec<Restore>, JobsError> {
        self.listed_restores(who, None).await
    }

    /// One of them by the id of its command.
    pub async fn restore_of(&self, who: Person, id: i64) -> Result<Restore, JobsError> {
        let mut restores = self.listed_restores(who, Some(id)).await?;
        restores.pop().ok_or(JobsError::Unknown)
    }

    async fn listed_restores(
        &self,
        who: Person,
        only: Option<i64>,
    ) -> Result<Vec<Restore>, JobsError> {
        let rows: Vec<RestoreRow> = sqlx::query_as(concat!(
            "SELECT commands.id, snapshot_id, json_extract(settings, '$.name') AS job_name,
                    started_ms, commands.device_id, devices.name AS device_name, created_ms, result,
                    rescue_session IS NOT NULL AS rescue
             FROM commands JOIN runs ON runs.id = snapshot_id JOIN jobs ON jobs.id = job_id
               JOIN devices ON devices.id = commands.device_id
             WHERE trial = 0 AND (?1 IS NULL OR commands.id = ?1) AND ",
            is_own!("?3"),
            " ORDER BY commands.id DESC LIMIT ?2",
        ))
        .bind(only)
        .bind(MAX_LISTED_RESTORES)
        .bind(who.member_id())
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                let answer = row.result.as_ref();
                let answer = answer.map(|sealed| self.unlock(Part::Result, row.id, sealed));
                let (result, rescue_disk) = match answer {
                    Some(Ok(StickResult { result, disk })) => (Some(Ok(result)), disk),
                    Some(Err(error)) => (Some(Err(error)), None),
                    None => (None, None),
                };
                let (state, kept) = match result {
                    None => (RunState::Running, 0),
                    Some(Ok(CommandResult::Restored {
                        failed: 0, kept, ..
                    })) => (RunState::Succeeded, kept),
                    Some(Ok(CommandResult::Restored { kept, .. })) => (RunState::Warnings, kept),
                    Some(Ok(CommandResult::Cancelled)) => (RunState::Cancelled, 0),
                    Some(_) => (RunState::Failed, 0),
                };
                Restore {
                    id: row.id,
                    snapshot_id: row.snapshot_id,
                    job_name: row.job_name,
                    snapshot_at: row.started_ms / 1000,
                    device_id: row.device_id,
                    device_name: row.device_name,
                    ordered_at: row.created_ms / 1000,
                    state,
                    kept,
                    // The caller adds what a restore that runs has said.
                    progress: None,
                    rescue: row.rescue,
                    rescue_disk,
                }
            })
            .collect())
    }

    /// The same order of the same person that is still open counts for this one. Somebody else's does
    /// not: they could withdraw it, or lose the right to it.
    async fn order(
        &self,
        tx: &mut SqliteConnection,
        by: Person,
        device: i64,
        action: &Action,
        now_ms: i64,
    ) -> Result<CommandStatus, JobsError> {
        require_access(tx, device).await?;
        let mut open = self.open(tx, device, &[], usize::MAX).await?;
        open.retain(|open| open.by == by);
        let open = open.iter().map(|open| &open.command);
        if let Some(same) = open.clone().find(|command| command.action == *action) {
            return Ok(CommandStatus {
                id: same.id,
                result: None,
            });
        }
        let snapshot = match action {
            Action::Restore(order) => Some(order.snapshot_id),
            Action::RestoreImage(order) => Some(order.snapshot_id),
            Action::TryRestore { snapshot_id, .. } => Some(*snapshot_id),
            Action::RunJob { .. }
            | Action::Browse { .. }
            | Action::ListDisks
            | Action::ListHooks
            | Action::ListFolders
            | Action::Measure { .. }
            | Action::Cover { .. }
            | Action::UpdateAgent { .. } => None,
        };
        let trial = matches!(action, Action::TryRestore { .. });
        let updates_to = match action {
            Action::UpdateAgent { version } => Some(version),
            _ => None,
        };
        let restores = matches!(action, Action::Restore(_) | Action::RestoreImage(_));
        let most = match by {
            Person::Admin => MAX_RESTORES,
            Person::Member(_) => MAX_RESTORES_OF_MEMBER,
        };
        let is_restore = |command: &&Command| {
            matches!(command.action, Action::Restore(_) | Action::RestoreImage(_))
        };
        if restores && open.filter(is_restore).count() >= most {
            return Err(JobsError::TooMany);
        }
        if let (true, Person::Member(member)) = (restores, by) {
            keeps_to_the_hour(tx, member, now_ms).await?;
        }
        // The id is part of the encryption, so the row comes first.
        let id = sqlx::query(
            "INSERT INTO commands
               (device_id, action, snapshot_id, trial, created_ms, updates_to, ordered_by)
             VALUES (?, x'', ?, ?, ?, ?, ?)",
        )
        .bind(device)
        .bind(snapshot)
        .bind(trial)
        .bind(now_ms)
        .bind(updates_to)
        .bind(by.member_id())
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        sqlx::query("UPDATE commands SET action = ? WHERE id = ?")
            .bind(self.lock(Part::Action, id, action)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        if restores {
            let about = device_name(tx, device).await?;
            note(tx, by, Deed::Restored, about.as_deref(), None, now_ms).await?;
        }
        Ok(CommandStatus { id, result: None })
    }

    /// The commands a device has not answered, without those it works on already. One that cannot
    /// be read does not hold up the others; [`Commands::tidy`] ends it.
    async fn open(
        &self,
        connection: &mut SqliteConnection,
        device: i64,
        working: &[i64],
        limit: usize,
    ) -> Result<Vec<Ordered>, JobsError> {
        let rows: Vec<(i64, Vec<u8>, Option<i64>)> = sqlx::query_as(
            "SELECT id, action, ordered_by FROM commands
             WHERE device_id = ? AND result IS NULL AND rescue_session IS NULL ORDER BY id",
        )
        .bind(device)
        .fetch_all(connection)
        .await?;
        Ok(rows
            .into_iter()
            .filter(|(id, ..)| !working.contains(id))
            .filter_map(|(id, action, by)| {
                let action = self.unlock(Part::Action, id, &action).ok()?;
                Some(Ordered {
                    command: Command { id, action },
                    by: Person::from_member_id(by),
                })
            })
            .take(limit)
            .collect())
    }

    /// What a poll is to hand out, for [`Commands::hand_over`].
    pub async fn for_device(
        &self,
        connection: &mut SqliteConnection,
        device: i64,
        working: &[i64],
    ) -> Result<Found, JobsError> {
        let mut commands = self
            .open(connection, device, working, MAX_HANDED_OUT)
            .await?;
        // An agent that went back to an older version cannot read an order for "keep both", and
        // then no poll at all. Such an order ends here instead of being handed out.
        let features: Option<String> =
            sqlx::query_scalar("SELECT features FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *connection)
                .await?;
        let features = features.unwrap_or_default();
        let (refused, rest): (Vec<_>, Vec<_>) = commands
            .into_iter()
            .partition(|ordered| lacks_feature(&ordered.command, &features).is_some());
        commands = rest;
        let refused = refused.into_iter().map(|ordered| ordered.command).collect();
        // Backups and trials wait for the end of the pause. Whoever wants files back does not.
        if is_paused(&mut *connection, device, now_ms()).await? {
            commands.retain(|ordered| !waits_in_pause(&ordered.command.action));
        }
        Ok(Found {
            device,
            working: working.to_vec(),
            features,
            commands,
            refused,
        })
    }

    /// The last step of a poll. The caller holds no connection.
    pub async fn hand_over(&self, found: Found) -> Result<Vec<Command>, JobsError> {
        let Found {
            device,
            working,
            features,
            commands: ordered,
            refused,
        } = found;
        // The last step before they go out, so that a withdrawal either comes before it or not at all.
        let mut commands = Vec::with_capacity(ordered.len());
        for Ordered { command, by } in ordered {
            let goes_out = match &command.action {
                Action::UpdateAgent { .. } => self.hand_out(command.id, now_ms()).await?,
                action => self.is_still_open_to(by, device, action).await?,
            };
            if goes_out {
                commands.push(command);
            } else if by != Person::Admin {
                self.close(command.id, &CommandResult::Cancelled, now_ms())
                    .await?;
            }
        }
        for command in refused {
            if let Some(reason) = lacks_feature(&command, &features) {
                self.close(command.id, &failed(reason), now_ms()).await?;
            }
        }
        let browses = self.browses();
        let asked = browses
            .open
            .iter()
            .filter(|(id, open)| open.device == device && !working.contains(id))
            .map(|(id, open)| Command {
                id: *id,
                action: open.question.action(),
            })
            .filter(|command| lacks_feature(command, &features).is_none());
        commands.extend(asked.take(MAX_HANDED_OUT));
        Ok(commands)
    }

    /// Whether whoever gave an order may still give it. Between the order and the poll of a device days
    /// can pass, in which a member was locked, lost a device, or a job was changed.
    async fn is_still_open_to(
        &self,
        by: Person,
        device: i64,
        action: &Action,
    ) -> Result<bool, JobsError> {
        if by == Person::Admin {
            return Ok(true);
        }
        let Action::Restore(order) = action else {
            // Members give no other orders.
            return Ok(false);
        };
        let mut tx = self.pool.begin().await?;
        let platform: Option<String> = sqlx::query_scalar(concat!(
            "SELECT platform FROM devices WHERE id = ?1 AND ",
            in_scope!("id", "?3"),
            " AND EXISTS (SELECT 1 FROM runs WHERE id = ?2 AND has_snapshot = 1 AND ",
            in_scope!("device_id", "?3"),
            ")"
        ))
        .bind(device)
        .bind(order.snapshot_id)
        .bind(by.member_id())
        .fetch_optional(&mut *tx)
        .await?;
        let Some(platform) = platform else {
            return Ok(false);
        };
        is_open_to_members(&mut tx, device, parse(&platform)?, order).await
    }

    /// Ends what a member who is gone ordered, unless a device works on it already.
    pub async fn withdraw_of(&self, member: i64, now_ms: i64) -> Result<(), JobsError> {
        let open: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM commands WHERE ordered_by = ? AND result IS NULL AND sign_ms IS NULL",
        )
        .bind(member)
        .fetch_all(&self.pool)
        .await?;
        for id in open {
            self.close(id, &CommandResult::Cancelled, now_ms).await?;
        }
        Ok(())
    }

    /// Notes that a device still works on these.
    pub async fn sign(&self, device: i64, working: &[i64], now_ms: i64) -> Result<(), JobsError> {
        for id in working {
            sqlx::query(
                "UPDATE commands SET sign_ms = ? WHERE id = ? AND device_id = ? AND result IS NULL
                   AND rescue_session IS NULL",
            )
            .bind(now_ms)
            .bind(id)
            .bind(device)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// The restore a device was asked for, until it has answered: what it may read of a snapshot.
    pub async fn restore(&self, device: i64, command: i64) -> Result<RestoreOrder, JobsError> {
        match self.opened(device, command, &[]).await? {
            Opened::Files(order) => Ok(order),
            Opened::Image(_) | Opened::Trial(_) => Err(JobsError::Over),
        }
    }

    /// The restore of an image a device was asked for, until it has answered.
    pub async fn image_restore(
        &self,
        device: i64,
        command: i64,
    ) -> Result<ImageRestoreOrder, JobsError> {
        match self.opened(device, command, &[]).await? {
            Opened::Image(order) => Ok(order),
            Opened::Files(_) | Opened::Trial(_) => Err(JobsError::Over),
        }
    }

    /// Whichever restore the device was asked for with this command, until it has answered. `tickets`
    /// are those of the files of a trial.
    pub async fn opened(
        &self,
        device: i64,
        command: i64,
        tickets: &[ReadTicket],
    ) -> Result<Opened, JobsError> {
        match self.open_action(device, command).await? {
            Action::Restore(order) => Ok(Opened::Files(order)),
            Action::RestoreImage(order) => Ok(Opened::Image(order)),
            // The key of the device alone opens nothing: see `proofs`.
            Action::TryRestore { .. } => match self.proofs.proven(command, tickets) {
                files if files.is_empty() => Err(JobsError::Over),
                files => Ok(Opened::Trial(files)),
            },
            Action::RunJob { .. }
            | Action::Browse { .. }
            | Action::ListDisks
            | Action::ListHooks
            | Action::ListFolders
            | Action::Measure { .. }
            | Action::Cover { .. }
            | Action::UpdateAgent { .. } => Err(JobsError::Over),
        }
    }

    /// What a device was asked, until it has answered.
    async fn open_action(&self, device: i64, command: i64) -> Result<Action, JobsError> {
        let action: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT action FROM commands WHERE id = ? AND device_id = ? AND result IS NULL
               AND rescue_session IS NULL",
        )
        .bind(command)
        .bind(device)
        .fetch_optional(&self.pool)
        .await?;
        self.unlock(Part::Action, command, &action.ok_or(JobsError::Over)?)
    }

    pub async fn status(&self, id: i64) -> Result<CommandStatus, JobsError> {
        self.status_of(Person::Admin, id).await
    }

    /// Of an order the person may know of.
    pub async fn status_of(&self, who: Person, id: i64) -> Result<CommandStatus, JobsError> {
        let result: Option<Vec<u8>> = sqlx::query_scalar(concat!(
            "SELECT result FROM commands WHERE id = ?1 AND ",
            is_own!("?2")
        ))
        .bind(id)
        .bind(who.member_id())
        .fetch_optional(&self.pool)
        .await?
        .ok_or(JobsError::Unknown)?;
        Ok(CommandStatus {
            id,
            result: result
                .map(|sealed| self.unlock(Part::Result, id, &sealed))
                .transpose()?,
        })
    }

    /// Takes a command back. A device in the middle of a restore notices with its next request. One
    /// that replaces its agent does not, so that order stays once it was handed out.
    pub async fn cancel(&self, id: i64, now_ms: i64) -> Result<(), JobsError> {
        self.cancel_of(Person::Admin, id, now_ms).await
    }

    /// The same for an order the person may know of.
    pub async fn cancel_of(&self, who: Person, id: i64, now_ms: i64) -> Result<(), JobsError> {
        self.status_of(who, id).await?;
        if self.close(id, &CommandResult::Cancelled, now_ms).await? {
            return Ok(());
        }
        // Says that it is unknown when it is.
        match self.status(id).await?.result {
            Some(_) => Err(JobsError::Over),
            None => Err(JobsError::Handed),
        }
    }

    /// Ends everything a device was asked for that lost its access. A restore that a job waits for
    /// counts as failed.
    pub async fn end_all(&self, device: i64, now_ms: i64) -> Result<(), JobsError> {
        self.browses()
            .open
            .retain(|_, asked| asked.device != device);
        let open: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM commands WHERE device_id = ? AND result IS NULL")
                .bind(device)
                .fetch_all(&self.pool)
                .await?;
        let ended = failed("the access of the device was taken away");
        for id in open {
            self.close(id, &ended, now_ms).await?;
        }
        Ok(())
    }

    /// Withdraws orders nobody took or can read, and forgets old answers.
    pub async fn tidy(&self, now_ms: i64) -> Result<(), JobsError> {
        let open: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT id, action FROM commands WHERE result IS NULL")
                .fetch_all(&self.pool)
                .await?;
        let ids: Vec<i64> = open.iter().map(|(id, _)| *id).collect();
        self.proofs.keep_only(&ids);
        for (id, action) in open {
            if let Err(error) = self.unlock::<Action>(Part::Action, id, &action) {
                eprintln!("error: {error}");
                let unreadable = failed("the order is damaged; give it again");
                self.close(id, &unreadable, now_ms).await?;
            }
        }
        let silent: Vec<(i64, i64, bool, bool, i64, Vec<u8>)> = sqlx::query_as(
            // A trial is a matter of minutes. However often its device says that it is at it, it does
            // not hold a backup for longer.
            "SELECT id, device_id, sign_ms IS NOT NULL, trial, created_ms, action FROM commands
             WHERE result IS NULL AND IIF(trial = 1, created_ms, COALESCE(sign_ms, handed_ms, created_ms)) <= ?",
        )
        .bind(now_ms - COMMAND_LIFE_MS)
        .fetch_all(&self.pool)
        .await?;
        for (id, device, taken, trial, created_ms, action) in silent {
            // Nobody asked a device that is paused.
            let mut connection = self.pool.acquire().await?;
            let paused = !taken && is_paused(&mut connection, device, now_ms).await?;
            drop(connection);
            let withdrawn = match paused {
                // Is no attempt that went wrong.
                true if trial => CommandResult::Cancelled,
                true => CommandResult::Failed {
                    message: "the backups of the device were paused for too long".into(),
                    reason: Some(Reason {
                        code: reason::PAUSED.to_owned(),
                        detail: None,
                    }),
                    warnings: Vec::new(),
                },
                // Counted as of the order, so that three of them are three days: a device that has gone
                // silent, or a stolen key that takes the orders away, does not go unnoticed.
                false if trial => {
                    let action = self.unlock(Part::Action, id, &action).ok();
                    let silence = CommandResult::Failed {
                        message: "the device did not answer".into(),
                        reason: Some(Reason {
                            code: reason::TRIAL_UNANSWERED.to_owned(),
                            detail: None,
                        }),
                        warnings: Vec::new(),
                    };
                    self.close_by(id, &silence, action.as_ref(), created_ms)
                        .await?;
                    continue;
                }
                false => failed("the device did not answer"),
            };
            self.close(id, &withdrawn, now_ms).await?;
        }
        for forget in [
            "DELETE FROM commands WHERE answered_ms <= ?",
            "DELETE FROM moves WHERE made_ms <= ?",
        ] {
            sqlx::query(forget)
                .bind(now_ms - ANSWER_LIFE_MS)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// The first answer counts; a repeated one is fine. A device that says `Done` is about to start
    /// the backup, so it hears when the order was withdrawn.
    pub async fn answer(
        &self,
        device: i64,
        command: i64,
        result: CommandResult,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        if command < 0 {
            return self.answer_browse(device, command, result);
        }
        let row: Option<(Vec<u8>, bool)> = sqlx::query_as(
            "SELECT action, result IS NOT NULL FROM commands
             WHERE id = ? AND device_id = ? AND rescue_session IS NULL",
        )
        .bind(command)
        .bind(device)
        .fetch_optional(&self.pool)
        .await?;
        let (action, over) = row.ok_or(JobsError::Unknown)?;
        let starts = matches!(result, CommandResult::Done);
        // One that is over may be so because its order cannot be read.
        if !over {
            let action = self.unlock(Part::Action, command, &action)?;
            if !answers(&result, &action) {
                return Err(JobsError::Answer);
            }
            let result = cut(result);
            if self
                .close_by(command, &result, Some(&action), now_ms)
                .await?
            {
                return Ok(());
            }
        }
        if !starts {
            return Ok(());
        }
        match self.status(command).await {
            Ok(status) if status.result == Some(CommandResult::Done) => Ok(()),
            Ok(_) | Err(JobsError::Damaged(_)) => Err(JobsError::Over),
            Err(error) => Err(error),
        }
    }

    /// Ends a command without its device. `false` when there is a result already, and for a withdrawal
    /// of an order to replace the agent that was handed out.
    async fn close(&self, id: i64, result: &CommandResult, now_ms: i64) -> Result<bool, JobsError> {
        self.close_by(id, result, None, now_ms).await
    }

    /// The order itself goes with it: it may hold a thousand paths, and nobody reads it any more.
    ///
    /// `answered`: what the device was asked, when the result is its answer or that it gave none. Only
    /// that says anything about a trial.
    async fn close_by(
        &self,
        id: i64,
        result: &CommandResult,
        answered: Option<&Action>,
        now_ms: i64,
    ) -> Result<bool, JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let closed = sqlx::query(
            "UPDATE commands SET result = ?, answered_ms = ?, action = x''
             WHERE id = ? AND result IS NULL AND NOT (? AND handed_ms IS NOT NULL)",
        )
        .bind(self.lock(Part::Result, id, result)?)
        .bind(now_ms)
        .bind(id)
        .bind(answered.is_none() && matches!(result, CommandResult::Cancelled))
        .execute(&mut *tx)
        .await?;
        if closed.rows_affected() == 0 {
            return Ok(false);
        }
        // In one with the result, so that a crash in between loses neither.
        if let Some(Action::TryRestore { snapshot_id, .. }) = answered {
            let shown = self.proofs.shown(id);
            self.trial_answered(&mut tx, *snapshot_id, shown, result, now_ms)
                .await?;
        }
        self.restore_over(&mut tx, id, result, now_ms).await?;
        tx.commit().await?;
        self.proofs.forget(id);
        Ok(true)
    }
}

/// Whether the member may give one more order to restore in this hour.
async fn keeps_to_the_hour(
    connection: &mut SqliteConnection,
    member: i64,
    now_ms: i64,
) -> Result<(), JobsError> {
    // Only restores: a member gives no other orders. Once this one is an hour old, there is room.
    let blocking: Option<i64> = sqlx::query_scalar(
        "SELECT created_ms FROM commands
         WHERE ordered_by = ? AND created_ms > ? AND created_ms <= ?
         ORDER BY created_ms DESC LIMIT 1 OFFSET ?",
    )
    .bind(member)
    .bind(now_ms - HOUR_MS)
    .bind(now_ms)
    .bind(MAX_RESTORES_PER_HOUR - 1)
    .fetch_optional(connection)
    .await?;
    match blocking {
        Some(since) => Err(JobsError::TooOften {
            seconds: u64::try_from((since + HOUR_MS - now_ms) / 1000).unwrap_or(0) + 1,
        }),
        None => Ok(()),
    }
}

/// Whether members may restore to this place at all: on the device the backup is from, to the
/// original place, or to a folder in or below a path that one of its jobs backs up, and there nothing
/// is overwritten.
///
/// Never on another device: below a folder the path from the backup is kept, and the agent becomes
/// the owner. Whoever may do everything on one device could so put a file of their choice where the
/// system of the other one runs it, such as `/cron.d/x` below `/etc`.
///
/// Nor into a folder of the system, see [`is_of_the_system`]: a job of a whole drive has them all.
async fn is_open_to_members(
    connection: &mut SqliteConnection,
    device: i64,
    platform: Platform,
    order: &RestoreOrder,
) -> Result<bool, JobsError> {
    if !order.same_device {
        return Ok(false);
    }
    let path = match &order.target {
        RestoreTarget::Original => return Ok(true),
        RestoreTarget::Folder { .. } if order.existing == Existing::Overwrite => return Ok(false),
        RestoreTarget::Folder { path } if is_of_the_system(platform, path) => return Ok(false),
        RestoreTarget::Folder { path } => path,
        RestoreTarget::Moved { .. } => return Ok(false),
    };
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT settings FROM jobs
         WHERE device_id = ? AND json_type(settings, '$.image') IS NULL",
    )
    .bind(device)
    .fetch_all(connection)
    .await?;
    for settings in jobs {
        let settings: JobSettings = from_json(&settings)?;
        let mut paths = settings.paths.iter();
        if paths.any(|below| rest_below(path, below, platform).is_some()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a folder belongs to the system or its programs. What lies there may be run with more rights
/// than whoever put it there has, and on Windows a file takes over the rights of the folder it comes
/// into: `C:/1.0` restored below the modules of PowerShell would be a module of everybody. The agent
/// follows no links and goes to no share for a member, so the path is the real one.
fn is_of_the_system(platform: Platform, path: &str) -> bool {
    const WINDOWS: [&str; 9] = [
        "windows",
        "program files",
        "program files (x86)",
        "program files (arm)",
        "programdata",
        "recovery",
        "system volume information",
        "$recycle.bin",
        "$winreagent",
    ];
    const UNIX: [&str; 23] = [
        "applications",
        "bin",
        "boot",
        "cores",
        "dev",
        "etc",
        "lib",
        "lib32",
        "lib64",
        "libx32",
        "library",
        "nix",
        "opt",
        "private",
        "proc",
        "root",
        "run",
        "sbin",
        "snap",
        "sys",
        "system",
        "usr",
        "var",
    ];
    let mut names = path.split('/');
    // The drive, or nothing before the first slash.
    names.next();
    let Some(first) = names.next() else {
        return false;
    };
    match platform {
        Platform::Windows => {
            // Windows drops them at the end, and `PROGRA~1` is another name of a folder.
            let first = first.trim_end_matches(['.', ' ']).to_lowercase();
            first.contains('~') || WINDOWS.contains(&first.as_str())
        }
        // The usual file system of a Mac does not tell upper and lower case apart.
        Platform::Macos => UNIX.contains(&first.to_lowercase().as_str()),
        Platform::Linux => UNIX.contains(&first),
    }
}

/// Why an agent with these features cannot be given the command: it would not read it, and then
/// no poll at all. Such a command ends instead of being handed out.
fn lacks_feature(command: &Command, features: &str) -> Option<&'static str> {
    match &command.action {
        Action::Restore(order)
            if order.existing == Existing::KeepBoth
                && !has_feature(features, FEATURE_KEEP_BOTH) =>
        {
            Some("the agent cannot keep both versions; update it and give the order again")
        }
        // Asked to restore without following links, it would follow them and say nothing.
        Action::Restore(order) if order.no_links && !has_feature(features, FEATURE_NO_LINKS) => {
            Some("the agent cannot restore without following links; update it and give the order again")
        }
        Action::Restore(order)
            if matches!(order.target, RestoreTarget::Moved { .. })
                && !has_feature(features, FEATURE_MOVED) =>
        {
            Some("the agent cannot restore a folder under another name; update it")
        }
        Action::RestoreImage(_) if !has_feature(features, FEATURE_IMAGE) => {
            Some("the agent cannot restore an image; update it and give the order again")
        }
        Action::RestoreImage(order)
            if order.disk.is_some() && !has_feature(features, FEATURE_DISKS) =>
        {
            Some("the agent cannot write a whole disk; update it and give the order again")
        }
        Action::Measure { .. } | Action::Cover { .. }
            if !has_feature(features, FEATURE_MEASURE) =>
        {
            Some("the agent cannot measure folders; update it")
        }
        Action::ListDisks if !has_feature(features, FEATURE_DISKS) => {
            Some("the agent does not know whole disks")
        }
        Action::ListHooks if !has_feature(features, FEATURE_HOOKS) => {
            Some("the agent does not know programs around a backup")
        }
        Action::ListFolders if !has_feature(features, FEATURE_FOLDERS) => {
            Some("the agent does not know the usual folders")
        }
        Action::TryRestore { .. } if !has_feature(features, FEATURE_TRIAL) => {
            Some("the agent cannot try out a restore")
        }
        Action::UpdateAgent { .. } if !has_feature(features, FEATURE_UPDATE) => {
            Some("the agent cannot replace itself")
        }
        _ => None,
    }
}

/// Whether a command starts a backup or a trial, which a pause holds back.
fn waits_in_pause(action: &Action) -> bool {
    matches!(action, Action::RunJob { .. } | Action::TryRestore { .. })
}

fn failed(message: &str) -> CommandResult {
    CommandResult::Failed {
        message: message.into(),
        reason: None,
        warnings: Vec::new(),
    }
}

/// Whether a result is one this command can have.
fn answers(result: &CommandResult, action: &Action) -> bool {
    match result {
        CommandResult::Done => {
            matches!(action, Action::RunJob { .. } | Action::UpdateAgent { .. })
        }
        CommandResult::Restored { .. } => {
            matches!(
                action,
                Action::Restore(_) | Action::RestoreImage(_) | Action::TryRestore { .. }
            )
        }
        // Never in the database.
        CommandResult::Browsed { .. }
        | CommandResult::Folders { .. }
        | CommandResult::Disks { .. }
        | CommandResult::Measured { .. }
        | CommandResult::Covered { .. } => false,
        CommandResult::Failed { .. } => true,
        // Only the server withdraws a command.
        CommandResult::Cancelled => false,
    }
}

/// The text in the brackets of a copy's name: the word of the request and the day of the order.
fn suffix_for(request: &RestoreRequest, now_ms: i64) -> Result<String, JobsError> {
    let label = request.copy_label.as_deref().unwrap_or(DEFAULT_COPY_LABEL);
    if !is_copy_label(label) || request.offset_minutes.abs() > MAX_OFFSET_MINUTES {
        return Err(JobsError::Copy);
    }
    let seconds = now_ms.div_euclid(1000) + i64::from(request.offset_minutes) * 60;
    let suffix = copy_suffix(label, seconds.div_euclid(24 * 60 * 60));
    is_copy_suffix(&suffix)
        .then_some(suffix)
        .ok_or(JobsError::Copy)
}

/// The lengths are the device's, so they are cut here.
fn cut(result: CommandResult) -> CommandResult {
    match result {
        CommandResult::Restored {
            files,
            bytes,
            kept,
            failed,
            warnings,
        } => CommandResult::Restored {
            files,
            bytes,
            kept,
            failed,
            warnings: Report::new(warnings, None, None).warnings,
        },
        CommandResult::Failed {
            message,
            reason,
            warnings,
        } => CommandResult::Failed {
            message: shortened(&message),
            reason: reason.and_then(sound),
            warnings: Report::new(warnings, None, None).warnings,
        },
        CommandResult::Browsed { .. }
        | CommandResult::Folders { .. }
        | CommandResult::Disks { .. }
        | CommandResult::Measured { .. }
        | CommandResult::Covered { .. }
        | CommandResult::Done
        | CommandResult::Cancelled => result,
    }
}

/// What a device says lies in a folder, without what cannot lie there.
fn listed(folder: Option<&str>, entries: Vec<BrowseEntry>, more: bool) -> CommandResult {
    let all = entries.len();
    let entries: Vec<_> = entries
        .into_iter()
        .filter_map(|entry| {
            validate_path(&entry.path).ok()?;
            let name = match folder {
                None => is_root(&entry.path).then_some(entry.path.as_str())?,
                Some("/") => entry.path.strip_prefix('/')?,
                Some(folder) => entry.path.strip_prefix(folder)?.strip_prefix('/')?,
            };
            let name = name.to_owned();
            let fits = folder.is_none() || !(name.is_empty() || name.contains('/'));
            fits.then_some(BrowseEntry { name, ..entry })
        })
        .take(MAX_BROWSE_ENTRIES)
        .collect();
    CommandResult::Browsed {
        more: more || entries.len() < all,
        entries,
    }
}

/// What a device says lies in its hook folder: the folder first, then the programs. Only names a
/// job may have, so nobody chooses one that could not be set.
fn hooks(entries: Vec<BrowseEntry>, more: bool) -> Option<CommandResult> {
    let mut entries = entries.into_iter();
    let folder = entries.next()?;
    if folder.path.len() > MAX_PATH_BYTES || folder.path.chars().any(char::is_control) {
        return None;
    }
    let programs = entries.filter(|entry| !entry.is_folder && is_hook_name(&entry.name));
    Some(CommandResult::Browsed {
        entries: std::iter::once(folder)
            .chain(programs.take(MAX_BROWSE_ENTRIES))
            .collect(),
        more,
    })
}

/// Where everything begins: `/` or a drive.
fn is_root(path: &str) -> bool {
    path == "/" || (path.len() == 2 && path.ends_with(':'))
}

/// Whether an absolute path has the form of this platform: a drive or a share on Windows.
fn is_path_of(platform: Platform, path: &str) -> bool {
    let windows = !path.starts_with('/') || path.starts_with("//");
    windows == (platform == Platform::Windows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_belongs_to_one_kind_of_platform() {
        for (path, windows) in [
            ("C:", true),
            ("D:/a", true),
            ("//nas/x", true),
            ("/a", false),
        ] {
            assert_eq!(is_path_of(Platform::Windows, path), windows, "{path}");
            assert_eq!(is_path_of(Platform::Linux, path), !windows, "{path}");
            assert_eq!(is_path_of(Platform::Macos, path), !windows, "{path}");
        }
    }

    #[test]
    fn the_folders_of_the_system_are_known_under_every_name() {
        use Platform::{Linux, Macos, Windows};
        for (platform, path, system) in [
            (Windows, "C:/Program Files/WindowsPowerShell/Modules", true),
            (Windows, "d:/WINDOWS", true),
            (Windows, "C:/ProgramData/x", true),
            (Windows, "C:/PROGRA~1/x", true),
            (Windows, "C:/Windows. ./x", true),
            (Windows, "C:/Users/me/Windows", false),
            (Windows, "C:", false),
            (Windows, "D:/Data", false),
            (Linux, "/etc", true),
            (Linux, "/var/www/html", true),
            (Linux, "/Library", false),
            (Linux, "/home/me/etc", false),
            (Linux, "/", false),
            (Linux, "/srv/data", false),
            (Macos, "/library/LaunchDaemons", true),
            (Macos, "/VAR/x", true),
            (Macos, "/Users/me/Library", false),
        ] {
            assert_eq!(is_of_the_system(platform, path), system, "{path}");
        }
    }

    #[test]
    fn a_list_holds_only_what_can_lie_in_the_folder() {
        let names = |folder: Option<&str>, paths: &[&str]| {
            let entry = |path: &&str| BrowseEntry {
                path: (*path).into(),
                name: "Documents".into(),
                is_folder: true,
                size: None,
            };
            match listed(folder, paths.iter().map(entry).collect(), false) {
                CommandResult::Browsed { entries, more } => {
                    let names: Vec<_> = entries.into_iter().map(|entry| entry.name).collect();
                    (names.join("|"), more)
                }
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(names(None, &["C:", "D:"]), ("C:|D:".into(), false));
        assert_eq!(
            names(None, &["/", "//evil/share", "/a"]),
            ("/".into(), true)
        );
        assert_eq!(names(Some("/"), &["/a", "/", "/a/b"]), ("a".into(), true));
        assert_eq!(names(Some("C:"), &["C:/a"]), ("a".into(), false));
        let wrong = ["/etc/../x", "/etcetera", "/etc", "/etc/a/b", "//evil/share"];
        assert_eq!(names(Some("/etc"), &wrong), (String::new(), true));
        let long = format!("/etc/{}", "x".repeat(200_000));
        assert_eq!(names(Some("/etc"), &[&long, "/etc/a"]), ("a".into(), true));
    }
}
