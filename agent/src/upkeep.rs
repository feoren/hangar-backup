//! What the service does besides backups: waking the computer for its schedule ([`crate::wake`])
//! and replacing itself ([`crate::update`]). Holds what both keep while the agent runs.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::agent::{
    CommandResult, DeviceLimits, AGENT_FEATURES, FEATURE_UPDATE, FEATURE_WAKE,
};
use hangar_backup_protocol::VERSION;
use jiff::Timestamp;
use tokio::sync::Notify;

use crate::api::Api;
use crate::update::{self, Refused, Release, Start};
use crate::wake::{self, Awake, Waker};
use crate::Settings;

/// Without either, as [`Default`] makes it, the agent neither wakes nor replaces itself.
#[derive(Default)]
pub struct Upkeep {
    pub release: Option<Release>,
    waker: Option<Mutex<Waker>>,
    /// The server wants the computer to wake for its schedule.
    wake: AtomicBool,
    /// The order to update that waits for the agent to have nothing else to do.
    pending: Mutex<Option<(i64, String)>>,
    restart: Notify,
    restarting: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Upkeep {
    pub fn new(settings: &Settings) -> Self {
        Self {
            release: Release::of_installation(settings),
            waker: wake::supported().then(|| Mutex::new(Waker::default())),
            ..Self::default()
        }
    }

    /// What the poll names.
    pub fn features(&self) -> String {
        let mut features = AGENT_FEATURES.to_owned();
        for (has, name) in [
            (self.waker.is_some(), FEATURE_WAKE),
            (self.release.is_some(), FEATURE_UPDATE),
        ] {
            if has {
                features.push(',');
                features.push_str(name);
            }
        }
        features
    }

    pub fn set_wake(&self, wake: bool) {
        self.wake.store(wake, Ordering::Relaxed);
    }

    pub fn can_wake(&self) -> bool {
        self.waker.is_some()
    }

    /// One look of the waker, see [`Waker::tick`]. Asks the system, so it may block a moment.
    pub fn tend(
        &self,
        pause: Option<Option<i64>>,
        limits: DeviceLimits,
        on_battery: bool,
        busy: bool,
        next: impl FnOnce(Timestamp) -> Option<Timestamp>,
    ) {
        let Some(waker) = &self.waker else {
            return;
        };
        let now = Timestamp::now();
        let wanted = self.wake.load(Ordering::Relaxed);
        let target = wanted.then(|| wake::target(pause, limits, on_battery, now, next));
        let target = target.flatten();
        lock(waker).tick(now, target, busy);
    }

    /// Held while a backup runs.
    pub fn awake_for_backup(&self) -> Option<Awake> {
        let waker = self
            .waker
            .as_ref()
            .filter(|_| self.wake.load(Ordering::Relaxed))?;
        lock(waker).awake_for_backup()
    }

    /// An order to update: its answer at once, or `None` when it is kept for later.
    pub fn order(&self, data: &Path, command: i64, version: String) -> Option<CommandResult> {
        if let Some(result) = update::answer(data, command, &version, VERSION) {
            return Some(result);
        }
        if self.release.is_none() {
            let why = match update::built_keys().first() {
                Some(_) => Refused::Failed("this agent is not an installed service".into()),
                None => Refused::Unsigned("this agent was built without a release key"),
            };
            return Some(why.result());
        }
        *lock(&self.pending) = Some((command, version));
        None
    }

    pub fn pending(&self) -> Option<(i64, String)> {
        lock(&self.pending).clone()
    }

    /// Fetches, checks, tries and places the new program, then asks for the restart.
    pub async fn update(&self, api: &Api) -> Option<(i64, CommandResult)> {
        let (command, version) = self.pending()?;
        let release = self.release.clone()?;
        let done = async {
            let content = update::fetch_agent(api, &release, &version).await?;
            let version = version.clone();
            tokio::task::spawn_blocking(move || {
                let data = release.data.clone();
                let test = |new: &Path| update::probe(new, &version, &data);
                update::swap(&release, command, &version, &content, test, |_| Ok(()))
            })
            .await
            .map_err(|error| Refused::Failed(error.to_string()))?
        };
        let done: Result<(), Refused> = done.await;
        *lock(&self.pending) = None;
        match done {
            Ok(()) => {
                crate::log(format!("version {version} takes over"));
                self.restart();
                None
            }
            Err(refused) => {
                crate::log(refused.to_string());
                Some((command, refused.result()))
            }
        }
    }

    pub fn answered(&self, data: &Path, command: i64) {
        update::answered(data, command);
    }

    pub fn restart(&self) {
        self.restarting.store(true, Ordering::SeqCst);
        self.restart.notify_one();
    }

    pub async fn restart_asked(&self) {
        self.restart.notified().await;
    }

    pub fn restarting(&self) -> bool {
        self.restarting.load(Ordering::SeqCst)
    }

    /// The server has answered: a new program stays, and the icon comes along.
    pub fn confirm(&self, data: &Path, api: &Api) {
        let Some(release) = self.release.clone() else {
            return;
        };
        if !update::confirm(data, &release.program, VERSION) {
            return;
        }
        crate::log(format!("version {VERSION} stays"));
        let api = api.clone();
        tokio::spawn(async move { update::update_tray(&api, &release, VERSION).await });
    }

    /// For a new program that has not reached the server: after [`update::CONFIRM_WITHIN`] the one
    /// before comes back.
    pub async fn give_up_the_new_one(&self, data: &Path) {
        tokio::time::sleep(update::CONFIRM_WITHIN).await;
        let Some(release) = &self.release else {
            return;
        };
        if update::on_trial(data, VERSION)
            && update::take_back(data, &release.program) == Start::Restart
        {
            self.restart();
        }
    }
}
