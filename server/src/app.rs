//! What the routes share.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::admin::Run;
use hangar_backup_protocol::agent::{BrowseEntry, CommandResult, RUN_TIMEOUT_SECONDS};
use hangar_backup_protocol::{Fingerprint, RunState, MAX_PATH_BYTES};
use tokio::sync::{watch, Notify, Semaphore};

use crate::admin::{Admin, AdminError};
use crate::attempts::Attempts;
use crate::clock::now_ms;
use crate::commands::Commands;
use crate::config::Config;
use crate::devices::Devices;
use crate::jobs::{Jobs, JobsError};
use crate::restores::Restores;
use crate::store::{RunOf, Store};

/// Bodies of chunks and pages in memory, received or sent, at the same time, altogether and per device.
const MAX_BODIES: usize = 32;
const MAX_BODIES_PER_DEVICE: usize = 8;
/// What a run that broke off has sent is kept this long for the next one to go on with.
const BROKEN_LIFE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

pub struct App {
    pub store: Store,
    pub admin: Admin,
    pub devices: Devices,
    pub jobs: Jobs,
    pub commands: Commands,
    pub restores: Restores,
    pub attempts: Attempts,
    pub tls: bool,
    pub public_url: Option<String>,
    /// Of the server's own certificate, when it has one.
    pub fingerprint: Option<Fingerprint>,
    /// How long a poll is held open without anything to say.
    pub poll_hold: Duration,
    /// Turns true when the server stops; ends the polls.
    pub stopping: watch::Sender<bool>,
    /// Told after every change of jobs, commands and devices, for the polls to look again.
    pub changes: watch::Sender<()>,
    /// How long a device may take to list a folder.
    pub browse_wait: Duration,
    stored: Mutex<Stored>,
    /// The open poll of each device. A new one ends it, so no device holds many connections.
    polls: Mutex<HashMap<i64, Arc<Notify>>>,
    /// What each device works on: the run and a path. Only in memory, because it names files.
    paths: Mutex<HashMap<i64, (i64, String)>>,
    /// How long a client may take nothing of its answer before it is cut off.
    pub write_timeout: Duration,
    /// How often silent runs and old orders are looked for.
    pub housekeeping: Duration,
    pub bodies: Bodies,
}

/// What the store takes on the disk, as measured last.
#[derive(Default)]
struct Stored {
    bytes: Option<u64>,
    measured: Option<Instant>,
    /// How long that took.
    took: Duration,
    /// The newest run that had ended by then.
    newest: Option<i64>,
    measuring: bool,
}

/// Measuring looks at every file of the store, so the overview shows an older value meanwhile.
const STORED_LIFE: Duration = Duration::from_secs(10 * 60);
/// A large store rests this many times as long as measuring it took, however many runs end.
const STORED_REST: u32 = 20;

pub enum Browsed {
    Folder(Vec<BrowseEntry>, bool),
    /// The device could not list the folder.
    Refused,
    Silent,
}

/// Limits what uploads and the answers to a restore take of the memory.
pub struct Bodies {
    all: Arc<Semaphore>,
    /// Pages far above the usual size, one at a time.
    pub large: Arc<Semaphore>,
    devices: Mutex<HashMap<i64, Arc<Semaphore>>>,
}

impl Bodies {
    fn new() -> Self {
        Self {
            all: Arc::new(Semaphore::new(MAX_BODIES)),
            large: Arc::new(Semaphore::new(1)),
            devices: Mutex::default(),
        }
    }

    /// Waits for a place; first among the device's own, so none waits in front of the others.
    pub async fn place(&self, device: i64) -> Option<impl Send + use<>> {
        let own = locked(&self.devices)
            .entry(device)
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_BODIES_PER_DEVICE)))
            .clone();
        let own = own.acquire_owned().await.ok()?;
        Some((own, self.all.clone().acquire_owned().await.ok()?))
    }
}

impl App {
    pub async fn new(
        store: Store,
        config: &Config,
        fingerprint: Option<Fingerprint>,
    ) -> Result<Self, AdminError> {
        Ok(Self {
            admin: Admin::open(store.pool()).await?,
            devices: Devices::new(store.pool()),
            jobs: Jobs::new(store.pool()),
            commands: Commands::new(store.pool(), store.seal("command")),
            restores: Restores::default(),
            store,
            attempts: Attempts::default(),
            tls: config.tls,
            public_url: config.public_url.clone(),
            fingerprint,
            poll_hold: Duration::from_secs(25),
            stopping: watch::Sender::new(false),
            changes: watch::Sender::new(()),
            browse_wait: Duration::from_secs(20),
            stored: Mutex::default(),
            polls: Mutex::default(),
            paths: Mutex::default(),
            write_timeout: Duration::from_secs(30),
            housekeeping: Duration::from_secs(30),
            bodies: Bodies::new(),
        })
    }

    /// Makes this the device's one poll and ends the one before. The answer tells when the next
    /// one does the same.
    pub fn take_poll(&self, device: i64) -> Arc<Notify> {
        let own = Arc::new(Notify::new());
        if let Some(earlier) = locked(&self.polls).insert(device, own.clone()) {
            earlier.notify_one();
        }
        own
    }

    /// One per device, so dead runs leave nothing behind.
    pub fn set_path(&self, of: RunOf, path: Option<String>) {
        let mut paths = locked(&self.paths);
        match path.filter(|path| path.len() <= MAX_PATH_BYTES) {
            Some(path) => paths.insert(of.device, (of.run, path)),
            None => paths.remove(&of.device),
        };
    }

    /// Only while the run is running: its last progress may come in after its end.
    pub fn path(&self, run: &Run) -> Option<String> {
        let paths = locked(&self.paths);
        let (of, path) = paths.get(&run.device_id)?;
        (*of == run.id && run.state == RunState::Running).then(|| path.clone())
    }

    pub fn forget_device(&self, device: i64) {
        locked(&self.paths).remove(&device);
        locked(&self.polls).remove(&device);
        locked(&self.bodies.devices).remove(&device);
        self.restores.forget(device);
    }

    /// What has to happen without anybody asking, until the server stops.
    pub async fn keep_house(&self) {
        let mut stopping = self.stopping.subscribe();
        while tokio::time::timeout(self.housekeeping, stopping.wait_for(|stop| *stop))
            .await
            .is_err()
        {
            self.tidy(now_ms()).await;
        }
    }

    pub async fn tidy(&self, now_ms: i64) {
        let timeout_ms = i64::try_from(RUN_TIMEOUT_SECONDS * 1000).unwrap_or(i64::MAX);
        if let Err(error) = self.store.fail_runs(now_ms - timeout_ms).await {
            eprintln!("error: ending silent runs: {error}");
        }
        if let Err(error) = self.store.forget_broken(now_ms - BROKEN_LIFE_MS).await {
            eprintln!("error: forgetting runs that broke off: {error}");
        }
        if let Err(error) = self.commands.tidy(now_ms).await {
            eprintln!("error: withdrawing old commands: {error}");
        }
    }

    /// What the store takes on the disk: the last value, measured again in the background once it
    /// is old or a run ended since. `newest` is the last run that ended.
    pub fn stored_bytes(self: &Arc<Self>, newest: Option<i64>) -> Option<u64> {
        let mut stored = locked(&self.stored);
        let age = stored.measured.map(|at| at.elapsed());
        let old = age.is_none_or(|age| age > STORED_LIFE);
        let rested = age.is_none_or(|age| age > stored.took * STORED_REST);
        if !stored.measuring && rested && (old || stored.newest != newest) {
            stored.measuring = true;
            stored.newest = newest;
            let app = self.clone();
            tokio::spawn(async move {
                let begin = Instant::now();
                let stopping = app.stopping.subscribe();
                let result = app.store.stored_bytes(move || *stopping.borrow()).await;
                let mut stored = locked(&app.stored);
                stored.measuring = false;
                stored.measured = Some(Instant::now());
                stored.took = begin.elapsed();
                match result {
                    Ok(Some(bytes)) => stored.bytes = Some(bytes),
                    Ok(None) => {}
                    Err(error) => eprintln!("error: measuring the store: {error}"),
                }
            });
        }
        stored.bytes
    }

    /// Asks a device what lies in a folder and waits for the answer.
    pub async fn browse(&self, device: i64, path: Option<String>) -> Result<Browsed, JobsError> {
        let mut browsing = self.commands.order_browse(device, path, now_ms()).await?;
        self.changes.send_replace(());
        let mut stopping = self.stopping.subscribe();
        let answer = tokio::select! {
            answer = tokio::time::timeout(self.browse_wait, browsing.answer()) => {
                answer.ok().flatten()
            }
            _ = stopping.wait_for(|stop| *stop) => None,
        };
        Ok(match answer {
            Some(CommandResult::Browsed { entries, more }) => Browsed::Folder(entries, more),
            Some(_) => Browsed::Refused,
            None => Browsed::Silent,
        })
    }

    /// Whether browsers reach the server encrypted, so the session cookie may insist on it.
    pub fn is_https(&self) -> bool {
        self.tls
            || self
                .public_url
                .as_ref()
                .is_some_and(|url| url.starts_with("https://"))
    }
}

fn locked<T>(map: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is a single step, so a panic leaves nothing half done.
    map.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn has_place(bodies: &Bodies, device: i64) -> Option<impl Send> {
        let wait = Duration::from_millis(50);
        tokio::time::timeout(wait, bodies.place(device))
            .await
            .ok()
            .flatten()
    }

    #[tokio::test]
    async fn no_device_takes_the_places_of_the_others() {
        let bodies = Bodies::new();
        let mut held = Vec::new();
        for _ in 0..MAX_BODIES_PER_DEVICE {
            held.push(has_place(&bodies, 1).await.unwrap());
        }
        assert!(has_place(&bodies, 1).await.is_none());
        for device in 2..=4 {
            for _ in 0..MAX_BODIES_PER_DEVICE {
                held.push(has_place(&bodies, device).await.unwrap());
            }
        }
        assert_eq!(held.len(), MAX_BODIES);
        assert!(has_place(&bodies, 5).await.is_none());
        held.clear();
        assert!(has_place(&bodies, 5).await.is_some());
    }
}
