//! The second copy of the store (ADR 0006): the same encrypted files in another place, a folder the
//! server's environment names or a bucket. Of each backup the chunks go first, then its lists, then
//! its manifest, so a manifest there means a complete backup. What was deleted here goes there
//! later, the manifest first. With the recovery key and `rebuild-database` the copy is a server.
//!
//! A marker says whose copy it is. Without one, on an empty disk or when nothing is plugged in,
//! nothing is written until the admin says so. Two servers that delete in one copy would each take
//! what only the other one knows, so the marker names the one server that may, and that one looks
//! at it again and again while it works. A server that was cloned has the same name: the marker also
//! has a number that every round draws anew, and whoever does not know the one that is there stops.

mod failure;
mod job;
mod marker;
mod place;
mod s3;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::watch::{
    CheckProgress, CopyError, CopyLowering, CopySettings, CopyStatus, CopyTarget, SECRET_KEPT,
};
use sqlx::SqlitePool;
use tokio::sync::{watch, Mutex, Notify};
use zeroize::Zeroizing;

use crate::activity::note;
use crate::clock::now_ms;
use crate::confirmed::Asked;
use crate::names::{name, parse};
use crate::outgoing::Outgoing;
use crate::person::Person;
use crate::store::copying::CopyFolder;
use crate::store::{LockClock, ObjectKind, Seal, SealError, Store, StoreError};
pub use failure::Failure;
use job::Job;
pub use job::Source;
use place::Place;
use s3::Bucket;

const PURPOSE: &str = "copy";
const SETTINGS_KEY: &str = "copy";
const MAX_SETTINGS_BYTES: usize = 64 * 1024;
const DEFAULT_KEEP_DAYS: u32 = 30;
const MAX_KEEP_DAYS: u32 = 365;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Without a new backup the copy is looked for this often, so a disk that is gone shows.
const LOOK_EVERY_MS: i64 = DAY_MS;
/// After a failure the next try comes after a minute, then after twice as long each time.
const RETRY: Duration = Duration::from_secs(60);
const MAX_RETRY: Duration = Duration::from_secs(15 * 60);

/// Of the files to delete, whose names take 32 bytes each: what is needed is found out again after
/// so many.
const AT_ONCE: usize = 1_000_000;

#[derive(Debug, thiserror::Error)]
pub enum CopyingError {
    /// Only what is wrong, never the value.
    #[error("the place of the second copy is not valid: {0}")]
    Target(&'static str),
    /// A session alone does not take away what the copy still has, nor fill its place for a year, nor
    /// have the server talk to an address of its choice.
    #[error("a new or other place, and other days, need the password")]
    Unconfirmed,
    #[error("the second copy is being made")]
    Running,
    #[error("the copy of another server is already there")]
    Foreign,
    #[error("the place of the second copy: {}", .0.cause)]
    Place(Failure),
    #[error("the settings of the second copy cannot be read")]
    Unreadable,
    #[error("encrypting the settings of the second copy: {0}")]
    Seal(#[from] SealError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(sqlx::FromRow)]
struct State {
    copy_id: Option<String>,
    listed_ms: Option<i64>,
    unsure: bool,
    cleaning: bool,
    complete_ms: Option<i64>,
    error: Option<String>,
    /// So many days still hold, up to that time of the clock of the lock period.
    kept_days: Option<u32>,
    kept_until_ms: Option<i64>,
}

impl State {
    /// The days of before, while they still hold.
    fn kept(&self, clock_ms: i64) -> Option<(u32, i64)> {
        self.kept_days
            .zip(self.kept_until_ms)
            .filter(|(_, until_ms)| *until_ms > clock_ms)
    }

    fn days(&self, settings: &CopySettings, clock_ms: i64) -> u32 {
        let kept = self.kept(clock_ms).map_or(0, |(days, _)| days);
        settings.keep_deleted_days.max(kept)
    }
}

/// When a failed copy is tried again.
#[derive(Default)]
struct Retry {
    failures: u32,
    next: Option<Instant>,
}

/// Not kept over a restart, which only makes one that is lost count as such a round later.
#[derive(Default)]
struct Missing {
    /// Disks may be changed in turn.
    copy_id: Option<String>,
    snapshots: HashSet<i64>,
}

pub struct SecondCopy {
    pool: SqlitePool,
    seal: Seal,
    key_id: String,
    folder: Option<CopyFolder>,
    wake: Notify,
    /// Somebody wants a copy now.
    wanted: AtomicBool,
    running: std::sync::Mutex<Option<CheckProgress>>,
    retry: std::sync::Mutex<Retry>,
    /// Told when the settings change: a copy to the old place ends.
    changed: watch::Sender<()>,
    /// Held by whoever writes to the copy.
    turn: Mutex<()>,
    /// Held by whoever changes the settings.
    saving: Mutex<()>,
    lock_clock: Arc<LockClock>,
    /// Which manifests only the copy still had and the last look there did not find.
    missing: std::sync::Mutex<Missing>,
    /// So many files are found to delete before the first of them go.
    at_once: usize,
}

/// What stands in the way of an attempt that ended without a failure.
enum Outcome {
    Complete,
    /// Nothing to do right now.
    Idle,
}

impl SecondCopy {
    pub fn new(store: &Store, folder: Option<CopyFolder>) -> Self {
        Self {
            pool: store.pool(),
            seal: store.seal(PURPOSE),
            key_id: store.key_id(),
            folder,
            wake: Notify::new(),
            wanted: AtomicBool::new(false),
            running: std::sync::Mutex::default(),
            retry: std::sync::Mutex::default(),
            changed: watch::Sender::new(()),
            turn: Mutex::default(),
            saving: Mutex::default(),
            lock_clock: store.lock_clock(),
            missing: std::sync::Mutex::default(),
            at_once: AT_ONCE,
        }
    }

    /// Fewer files at once than [`AT_ONCE`].
    pub fn set_at_once(&mut self, files: usize) {
        self.at_once = files.max(1);
    }

    fn running(&self) -> MutexGuard<'_, Option<CheckProgress>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn retry(&self) -> MutexGuard<'_, Retry> {
        self.retry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// With the secret, for the server itself.
    async fn stored(&self) -> Result<CopySettings, CopyingError> {
        Ok(self.saved().await?.unwrap_or(CopySettings {
            target: None,
            keep_deleted_days: DEFAULT_KEEP_DAYS,
        }))
    }

    /// `None` before anybody saved some.
    async fn saved(&self) -> Result<Option<CopySettings>, CopyingError> {
        let sealed: Option<Vec<u8>> = sqlx::query_scalar("SELECT value FROM meta WHERE key = ?")
            .bind(SETTINGS_KEY)
            .fetch_optional(&self.pool)
            .await?;
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        self.seal
            .open(PURPOSE.as_bytes(), &sealed, MAX_SETTINGS_BYTES)
            .map(Zeroizing::new)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .map(Some)
            .ok_or(CopyingError::Unreadable)
    }

    async fn state(&self) -> Result<State, sqlx::Error> {
        sqlx::query_as(
            "SELECT copy_id, listed_ms, unsure, cleaning, complete_ms, error,
                    kept_days, kept_until_ms FROM copy_state",
        )
        .fetch_one(&self.pool)
        .await
    }

    /// When the copy last held everything.
    pub async fn complete_ms(&self) -> Result<Option<i64>, sqlx::Error> {
        Ok(self.state().await?.complete_ms)
    }

    pub async fn status(&self, store: &Store) -> Result<CopyStatus, CopyingError> {
        let mut settings = self.stored().await?;
        if let Some(CopyTarget::S3 { secret_key, .. }) = &mut settings.target {
            *secret_key = SECRET_KEPT.to_owned();
        }
        let state = self.state().await?;
        let running = *self.running();
        let kept = state.kept(self.lock_clock.now_ms());
        let kept = kept.filter(|(days, _)| *days > settings.keep_deleted_days);
        let lowering = kept.and_then(|(days, until_ms)| {
            let from = self.lock_clock.until(Some(until_ms))?;
            Some(CopyLowering { days, from })
        });
        Ok(CopyStatus {
            looking: settings.target.is_some() && state.listed_ms.is_none(),
            settings,
            lowering,
            folder_available: self.folder.is_some(),
            running,
            complete_at: state.complete_ms.map(|ms| ms / 1000),
            snapshots: store.copied_snapshots().await?,
            error: state.error.as_deref().map(parse).transpose()?,
        })
    }

    /// For how many days what was deleted stays in the copy at this time of the clock of the lock
    /// period.
    pub async fn days_in_force(&self, clock_ms: i64) -> Result<u32, CopyingError> {
        let settings = self.stored().await?;
        Ok(self.state().await?.days(&settings, clock_ms))
    }

    /// For whoever answers for it, not for a request: see [`SecondCopy::save_asked`].
    pub async fn save(&self, new: CopySettings) -> Result<(), CopyingError> {
        self.save_asked(new, Asked::Trusted).await
    }

    /// Fewer days hold only once those of before have passed: whoever deletes backups and takes over
    /// a session of the admin cannot have the copy forget them, too, before somebody sees it.
    pub async fn save_asked(
        &self,
        mut new: CopySettings,
        asked: Asked<'_>,
    ) -> Result<(), CopyingError> {
        let _saving = self.saving.lock().await;
        let saved = self.saved().await?;
        let is_first = saved.is_none();
        let old = saved.unwrap_or(CopySettings {
            target: None,
            keep_deleted_days: DEFAULT_KEEP_DAYS,
        });
        if new.keep_deleted_days > MAX_KEEP_DAYS {
            return Err(CopyingError::Target("the days"));
        }
        if let Some(CopyTarget::S3 {
            endpoint,
            bucket,
            access_key,
            secret_key,
            ..
        }) = &mut new.target
        {
            if secret_key == SECRET_KEPT {
                // Only for the same place and user: otherwise whoever sits at the browser of the
                // admin could have the secret used against a server of theirs.
                *secret_key = match &old.target {
                    Some(CopyTarget::S3 {
                        endpoint: old_endpoint,
                        bucket: old_bucket,
                        access_key: old_access_key,
                        secret_key,
                        ..
                    }) if (old_endpoint, old_bucket, old_access_key)
                        == (&*endpoint, &*bucket, &*access_key) =>
                    {
                        secret_key.clone()
                    }
                    _ => {
                        return Err(CopyingError::Target(
                            "the secret key has to be entered again",
                        ))
                    }
                };
            }
        }
        match &new.target {
            None => {}
            Some(CopyTarget::Folder) if self.folder.is_some() => {}
            Some(CopyTarget::Folder) => {
                return Err(CopyingError::Target("the server has no folder for it"));
            }
            Some(CopyTarget::S3 { .. }) => {
                Bucket::new(&new.target, &Outgoing::default()).map_err(CopyingError::Target)?;
            }
        }
        let moved = place_of(&old.target) != place_of(&new.target);
        let shorter = !is_first && new.keep_deleted_days < old.keep_deleted_days;
        let weaker = shorter || (moved && old.target.is_some());
        // Against the usual days also the first time: a database made anew forgot those of before.
        // The first place needs it as well: the server talks to it by itself once it is saved, and
        // what comes of that tells whether something answers there.
        let needs_more = new.keep_deleted_days != old.keep_deleted_days || old.target != new.target;
        if needs_more && matches!(asked, Asked::Session) {
            return Err(CopyingError::Unconfirmed);
        }
        let changed = old != new;
        let plain = serde_json::to_vec(&new).map(Zeroizing::new);
        let plain = plain.map_err(|_| CopyingError::Unreadable)?;
        let sealed = self.seal.seal(PURPOSE.as_bytes(), &plain)?;
        // Ends a copy that is running, and waits until it has.
        self.changed.send_replace(());
        let _turn = self.turn.lock().await;
        let state = self.state().await?;
        let clock_ms = self.lock_clock.now_ms();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if needs_more && !asked.is_enough(&mut tx).await? {
            return Err(CopyingError::Unconfirmed);
        }
        if shorter {
            let passed = clock_ms + i64::from(old.keep_deleted_days) * DAY_MS;
            let (days, until_ms) = match state.kept(clock_ms) {
                Some((days, until_ms)) if days > old.keep_deleted_days => {
                    (days, until_ms.max(passed))
                }
                _ => (old.keep_deleted_days, passed),
            };
            sqlx::query("UPDATE copy_state SET kept_days = ?, kept_until_ms = ?")
                .bind(days)
                .bind(until_ms)
                .execute(&mut *tx)
                .await?;
        }
        if changed {
            let deed = match weaker {
                true => Deed::CopyWeakened,
                false => Deed::CopyChanged,
            };
            note(&mut tx, Person::Admin, deed, None, None, now_ms()).await?;
        }
        sqlx::query("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")
            .bind(SETTINGS_KEY)
            .bind(sealed)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE copy_state SET error = NULL, error_since_ms = NULL")
            .execute(&mut *tx)
            .await?;
        if moved {
            // What the tables say is about the other place.
            sqlx::query(
                "UPDATE copy_state SET copy_id = NULL, listed_ms = NULL, complete_ms = NULL,
                   unsure = 0, cleaning = 0",
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM copied_manifests")
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        self.try_soon();
        Ok(())
    }

    fn try_soon(&self) {
        *self.retry() = Retry::default();
        self.wanted.store(true, Ordering::SeqCst);
        self.wake.notify_one();
    }

    pub async fn woken(&self) {
        self.wake.notified().await;
    }

    /// Begins one now, which [`SecondCopy::round`] then does.
    pub async fn start(&self) -> Result<(), CopyingError> {
        if self.stored().await?.target.is_none() {
            return Err(CopyingError::Target("there is none"));
        }
        {
            let mut running = self.running();
            if running.is_some() {
                return Err(CopyingError::Running);
            }
            *running = Some(CheckProgress {
                started_at: now_ms() / 1000,
                checked: 0,
                total: 0,
            });
        }
        self.try_soon();
        Ok(())
    }

    fn place(
        &self,
        settings: &CopySettings,
        store: &Store,
        out: &Outgoing,
    ) -> Result<Option<Place>, Failure> {
        let place = match (&settings.target, &self.folder) {
            (None, _) => return Ok(None),
            (Some(CopyTarget::Folder), Some(folder)) => Place::Folder {
                folder: folder.clone(),
                reserve: store.reserve(),
            },
            (Some(CopyTarget::Folder), None) => {
                let cause = "HANGAR_BACKUP_COPY is not set any more";
                return Err(Failure::new(CopyError::Unreachable, cause));
            }
            (Some(CopyTarget::S3 { .. }), _) => {
                let bucket = Bucket::new(&settings.target, out);
                Place::Bucket(bucket.map_err(|what| Failure::new(CopyError::Failed, what))?)
            }
        };
        Ok(Some(place))
    }

    /// Where damaged objects come back from; empty without a copy.
    pub async fn source(&self, store: &Store, out: &Outgoing) -> Source {
        let place = match self.stored().await {
            Ok(settings) => self.place(&settings, store, out),
            Err(error) => {
                eprintln!("error: {error}");
                Ok(None)
            }
        };
        Source {
            place: place.unwrap_or_else(|failure| {
                eprintln!("error: the second copy: {}", failure.cause);
                None
            }),
            limits: ObjectKind::ALL.map(|kind| (kind, store.max_sealed_bytes(kind))),
            told: false,
        }
    }

    /// Copies what is new and deletes what has been gone long enough, when there is any reason to.
    pub async fn round(
        &self,
        store: &Store,
        out: &Outgoing,
        stopping: &watch::Sender<bool>,
    ) -> Result<(), CopyingError> {
        let mut changed = self.changed.subscribe();
        let _turn = self.turn.lock().await;
        // Cleared also when this is dropped at the end of the server.
        let _running = Running(self);
        let wanted = self.wanted.swap(false, Ordering::SeqCst);
        let settings = self.stored().await?;
        if settings.target.is_none() {
            return Ok(());
        }
        let state = self.state().await?;
        let waits = self.retry().next.is_some_and(|next| next > Instant::now());
        if !wanted && (waits || !self.is_due(store, &settings, &state).await?) {
            return Ok(());
        }
        {
            let mut running = self.running();
            running.get_or_insert(CheckProgress {
                started_at: now_ms() / 1000,
                checked: 0,
                total: 0,
            });
        }
        let work = async {
            let place = self.place(&settings, store, out)?;
            let Some(place) = place else {
                return Ok(Outcome::Idle);
            };
            let job = Job {
                copy: self,
                store,
                place: &place,
                stopping,
            };
            job.run(state.days(&settings, self.lock_clock.now_ms()))
                .await
        };
        let result = tokio::select! {
            result = work => result,
            // The settings are other ones now; the next round begins anew.
            _ = changed.changed() => {
                self.try_soon();
                return Ok(());
            }
        };
        match result {
            Ok(Outcome::Idle) => {}
            // Whatever failed then says nothing about the copy.
            Err(_) if *stopping.borrow() => {}
            Ok(Outcome::Complete) => {
                if state.error.is_some() {
                    println!("the second copy goes on");
                }
                *self.retry() = Retry::default();
                sqlx::query("UPDATE copy_state SET error = NULL, error_since_ms = NULL")
                    .execute(&self.pool)
                    .await?;
            }
            Err(failure) => {
                let kind = name(failure.kind)?;
                // The same again would only fill the log.
                if state.error.as_ref() != Some(&kind) {
                    eprintln!("error: the second copy stopped: {}", failure.cause);
                }
                sqlx::query(
                    "UPDATE copy_state SET error = ?, error_since_ms = COALESCE(error_since_ms, ?)",
                )
                .bind(kind)
                .bind(now_ms())
                .execute(&self.pool)
                .await?;
                let mut retry = self.retry();
                let wait = RETRY * (1 << retry.failures.min(8));
                retry.next = Some(Instant::now() + wait.min(MAX_RETRY));
                retry.failures += 1;
            }
        }
        Ok(())
    }

    async fn is_due(
        &self,
        store: &Store,
        settings: &CopySettings,
        state: &State,
    ) -> Result<bool, CopyingError> {
        let now = now_ms();
        let looked = state.complete_ms.unwrap_or(0);
        if state.error.is_some() || state.cleaning || (now - looked).abs() > LOOK_EVERY_MS {
            return Ok(true);
        }
        if !store.uncopied().await?.is_empty() {
            return Ok(true);
        }
        store.note_gone_manifests(now).await?;
        let days = state.days(settings, self.lock_clock.now_ms());
        let before = now - i64::from(days) * DAY_MS;
        Ok(!store.gone_manifests(before).await?.0.is_empty())
    }
}

struct Running<'a>(&'a SecondCopy);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        // One that was ordered meanwhile stays announced.
        if !self.0.wanted.load(Ordering::SeqCst) {
            *self.0.running() = None;
        }
    }
}

/// What makes a place another one.
fn place_of(target: &Option<CopyTarget>) -> Option<[&str; 3]> {
    match target {
        None => None,
        Some(CopyTarget::Folder) => Some([""; 3]),
        Some(CopyTarget::S3 {
            endpoint,
            bucket,
            prefix,
            ..
        }) => Some([endpoint, bucket, prefix]),
    }
}
