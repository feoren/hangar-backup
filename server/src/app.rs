//! What the routes share.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::admin::{CommandStatus, Device, Expected, Run, SweepBlocked};
use hangar_backup_protocol::agent::{BrowseEntry, CommandResult, Counted, RUN_TIMEOUT_SECONDS};
use hangar_backup_protocol::disk::DiskList;
use hangar_backup_protocol::ease::{AgentUpdate, Suggestions, UpdateOrder};
use hangar_backup_protocol::{Fingerprint, RunState, Target, MAX_PATH_BYTES};
use tokio::sync::{watch, Notify, Semaphore};

use crate::activity::ActivityLog;
use crate::admin::{Admin, AdminError};
use crate::agents::{is_newer, Agents, AgentsError};
use crate::attempts::Attempts;
use crate::check::{Around, Check};
use crate::clock::now_ms;
use crate::commands::{self, Browsing, Commands};
use crate::config::Config;
use crate::copy::SecondCopy;
use crate::devices::{DeviceError, Devices};
use crate::drill::Drill;
use crate::exports::Exports;
use crate::heartbeat::Heartbeat;
use crate::image_files::Places;
use crate::jobs::{Jobs, JobsError};
pub use crate::limits::Paces;
use crate::limits::LARGE_BODY_BYTES;
use crate::members::Members;
use crate::notices::{CopyFigure, Disk, Notices};
use crate::outgoing::Outgoing;
use crate::passkeys::Passkeys;
use crate::person::Person;
use crate::proxies::TrustedProxies;
use crate::rescue::Rescue;
use crate::restores::{RestoreError, Restores};
use crate::room::Room;
use crate::server_update::ServerUpdates;
use crate::shares::Shares;
use crate::store::{RunOf, Store, StoreError, Sweep};
use crate::tickets::Tickets;
use crate::tls::Identity;

/// The last word of a running backup that is not worth keeping in the database.
struct Heard {
    run: i64,
    path: Option<String>,
    counted: Option<Counted>,
    at_ms: i64,
}

/// Memory for the bodies of chunks and pages, received or sent, altogether and for each device, in
/// KiB: six of the largest chunks for one device. Large bodies have a place of their own instead.
const BODY_ROOM: usize = 48 * 1024;
const BODY_ROOM_EACH: usize = 24 * 1024;
/// What a page takes that is read from the store before anybody knows its size: once as it is and
/// once as it is sent, both of the usual size.
pub const PAGE_ROOM: u64 = 8 * 1024 * 1024;
/// Programs sent at the same time, the installer included; more get 503 (ADR 0004).
pub const MAX_PROGRAM_DOWNLOADS: usize = 16;
/// Folders sent as a ZIP at the same time; more get 503 (ADR 0007). One of them is the admin's.
const MAX_ZIPS: usize = 2;
/// Memory for downloads and previews of files, in KiB. The share of a member holds six files with
/// the largest chunks and their lists: as many connections as a browser opens to one server.
const DOWNLOAD_ROOM: usize = 75 * 1024;
const DOWNLOAD_ROOM_OF_MEMBERS: usize = 2 * DOWNLOAD_ROOM_EACH;
const DOWNLOAD_ROOM_EACH: usize = 25 * 1024;
/// Requests that read file lists at the same time: folders, searches, a file to be downloaded.
const MAX_LISTS: usize = 4;
const MAX_LISTS_OF_MEMBERS: usize = 3;
const MAX_LISTS_EACH: usize = 2;
/// Downloads through links at the same time and in KiB what they have in memory, each with the part of
/// one link. Apart from all others: strangers keep nobody out who is signed in.
const MAX_SHARE_DOWNLOADS: usize = 16;
const MAX_SHARE_DOWNLOADS_EACH: usize = 8;
const SHARE_ROOM: usize = 2 * SHARE_ROOM_EACH;
const SHARE_ROOM_EACH: usize = 25 * 1024;
/// File lists read for them at the same time.
const MAX_SHARE_LISTS: usize = 2;
/// Folders sent through links as a ZIP at the same time, and through one link.
const MAX_SHARE_ZIPS: usize = 4;
const MAX_SHARE_ZIPS_EACH: usize = 2;
/// What a run that broke off has sent is kept this long for the next one to go on with.
const BROKEN_LIFE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// A run that sends nothing of its files for so long stands still. More than a run may wait for the
/// end of a pause (two hours) and for the program before it (one hour).
const STALLED_MS: i64 = 6 * 60 * 60 * 1000;

pub struct App {
    pub store: Store,
    pub admin: Admin,
    pub members: Members,
    pub activity: ActivityLog,
    pub devices: Devices,
    pub jobs: Jobs,
    pub commands: Commands,
    pub restores: Restores,
    pub rescue: Rescue,
    pub shares: Shares,
    pub exports: Exports,
    pub passkeys: Passkeys,
    pub attempts: Attempts,
    /// Wrong codes of boot sticks alone, so guessing them keeps nobody from signing in.
    pub rescue_attempts: Attempts,
    /// Wrong links to files, for the same reason.
    pub share_attempts: Attempts,
    /// For what the browser loads without the secret of the page.
    pub(crate) tickets: Tickets,
    pub tls: bool,
    pub public_url: Option<String>,
    /// Whose `X-Forwarded-For` counts when the server has no TLS of its own.
    pub trusted_proxies: TrustedProxies,
    /// Of the server's own certificate, when it has one.
    pub fingerprint: Option<Fingerprint>,
    /// Of the public key of that certificate, for `curl --pinnedpubkey`.
    pub pin: Option<String>,
    /// The programs the server hands out.
    pub agents: Agents,
    /// One place per program being sent: the route is public, and each holds memory and a file.
    pub program_downloads: Arc<Semaphore>,
    /// One place per folder being sent as a ZIP: each reads the store as fast as it can.
    pub zips: Room,
    /// In KiB: what downloads and previews of files have in memory until the client took it.
    pub downloads: Room,
    /// One place per request that reads file lists, until its answer is made.
    pub lists: Room,
    /// The same three for downloads through links; the part of a member is that of one link.
    pub share_downloads: Room,
    pub share_room: Room,
    pub share_lists: Room,
    pub share_zips: Room,
    /// For reading files out of the images of disks.
    pub image_files: Places,
    /// How long a poll is held open without anything to say.
    pub poll_hold: Duration,
    /// Turns true when the server stops; ends the polls.
    pub stopping: watch::Sender<bool>,
    /// Told after every change of jobs, commands and devices, for the polls to look again.
    pub changes: watch::Sender<()>,
    /// The devices that were removed or lost their access since the server started; ends what they
    /// ask for right now. No number is given twice.
    pub gone: watch::Sender<HashSet<i64>>,
    pub notices: Notices,
    pub check: Check,
    /// Without a folder until whoever starts the server gives it one.
    pub copy: SecondCopy,
    /// How the server reaches others.
    pub outgoing: Outgoing,
    /// `None` until whoever starts the server gives it one.
    pub heartbeat: Option<Heartbeat>,
    pub drill: Drill,
    pub server_update: ServerUpdates,
    /// How long a device may take to list a folder.
    pub browse_wait: Duration,
    /// The same for a measure and a check before deleting, which take longer.
    pub measure_wait: Duration,
    stored: Mutex<Stored>,
    /// When the use of each device was measured, and how long that took.
    measured: Mutex<HashMap<i64, (Instant, Duration)>>,
    sweeps: Mutex<Sweeps>,
    /// The open poll of each device. A new one ends it, so no device holds many connections.
    polls: Mutex<HashMap<i64, Arc<Notify>>>,
    /// What each device works on: the run and a path. Only in memory, because it names files.
    paths: Mutex<HashMap<i64, Heard>>,
    /// How slowly a client may take its answers or send its bodies.
    pub paces: Paces,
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

/// A device whose backups change all the time is still measured that often. Until then its older
/// number counts, see `use_holds`.
const MAX_USE_REST: Duration = Duration::from_secs(6 * 60 * 60);

/// Without a measurement for so long the server makes one.
const NOTED_MS: i64 = 12 * 60 * 60 * 1000;

/// How the last sweep went.
#[derive(Default)]
struct Sweeps {
    /// When it ended, and how long it took.
    last: Option<(Instant, Duration)>,
    /// When one looked at everything.
    complete: Option<Instant>,
    /// Since when deleted snapshots wait, and for what.
    waiting: Option<(Instant, WaitsFor)>,
    blocked: Option<SweepBlocked>,
    /// The deleted snapshots that waited for it.
    tried: Vec<i64>,
}

/// Also without a deleted snapshot: runs that broke off leave chunks behind.
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// A sweep reads every file list, so the store rests this many times as long as that took.
const SWEEP_REST: u32 = 20;
/// What keeps a sweep from deleting rarely goes away by itself.
const BLOCKED_REST: Duration = Duration::from_secs(60 * 60);

/// What left no time for a sweep since the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitsFor {
    Backups,
    Copy,
    Both,
}

impl WaitsFor {
    fn and(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            Self::Both
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Backups => "backups have been running for two days",
            Self::Copy => "the second copy has been listed or cleaned up for two days",
            Self::Both => "backups and the second copy have left no time for it for two days",
        }
    }
}

/// After that the admin hears that there was no time for a sweep.
const MAX_WAITING: Duration = Duration::from_secs(48 * 60 * 60);

/// Why the newer agents of the devices cannot be told or ordered.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error(transparent)]
    Jobs(#[from] JobsError),
    #[error(transparent)]
    Agents(#[from] AgentsError),
}

pub enum Browsed {
    Folder(Vec<BrowseEntry>, bool),
    /// The device could not list the folder.
    Refused,
    Silent,
}

/// What a device says about its disks.
pub enum Disks {
    Listed(DiskList),
    Refused,
    Silent,
}

impl Sweeps {
    /// Something came before the sweep was through. Neither a device nor the copy may keep it from
    /// ever ending without the admin knowing.
    fn put_off(&mut self, by: WaitsFor, gone: bool) {
        let (since, waits_for) = self
            .waiting
            .map_or_else(|| (Instant::now(), by), |(since, old)| (since, old.and(by)));
        self.waiting = Some((since, waits_for));
        if gone && since.elapsed() > MAX_WAITING && self.blocked.is_none() {
            eprintln!("error: nothing can be deleted: {}", waits_for.reason());
            self.blocked = Some(SweepBlocked { snapshot_id: None });
        }
    }

    /// `gone`: the deleted snapshots that wait for a sweep.
    fn due(&self, gone: &[i64]) -> bool {
        let Some((ended, took)) = self.last else {
            return true;
        };
        let rested = |rest| ended.elapsed() > rest;
        match &self.blocked {
            // The admin may just have deleted what was in the way.
            Some(_) => gone.iter().any(|id| !self.tried.contains(id)) || rested(BLOCKED_REST),
            None => {
                let complete = self.complete.is_some_and(|at| at.elapsed() < SWEEP_EVERY);
                (!gone.is_empty() || !complete) && rested(took * SWEEP_REST)
            }
        }
    }
}

/// Limits what uploads and the answers to a restore take of the memory.
pub struct Bodies {
    all: Arc<Semaphore>,
    /// Pages far above the usual size, one at a time.
    large: Arc<Semaphore>,
    devices: Mutex<HashMap<i64, OwnBodies>>,
}

/// Those of one device.
#[derive(Clone)]
struct OwnBodies {
    all: Arc<Semaphore>,
    /// So that a device has at most one large page in the queue, and the next one is another's.
    large: Arc<Semaphore>,
}

impl Bodies {
    fn new() -> Self {
        Self {
            all: Arc::new(Semaphore::new(BODY_ROOM)),
            large: Arc::new(Semaphore::new(1)),
            devices: Mutex::default(),
        }
    }

    /// Waits for room for so many bytes; first among the device's own, so none waits in front of
    /// the others.
    pub async fn place(&self, device: i64, bytes: u64) -> Option<impl Send + use<>> {
        let own = locked(&self.devices)
            .entry(device)
            .or_insert_with(|| OwnBodies {
                all: Arc::new(Semaphore::new(BODY_ROOM_EACH)),
                large: Arc::new(Semaphore::new(1)),
            })
            .clone();
        let (own, all, units) = match bytes > LARGE_BODY_BYTES {
            true => (own.large, &self.large, 1),
            false => (
                own.all,
                &self.all,
                u32::try_from(bytes.div_ceil(1024)).ok()?.max(1),
            ),
        };
        let own = own.acquire_many_owned(units).await.ok()?;
        Some((own, all.clone().acquire_many_owned(units).await.ok()?))
    }
}

impl App {
    pub async fn new(
        store: Store,
        config: &Config,
        identity: Option<&Identity>,
    ) -> Result<Self, AdminError> {
        Ok(Self {
            admin: Admin::open(&store).await?,
            members: Members::new(store.pool()),
            activity: ActivityLog::new(store.pool()),
            devices: Devices::new(store.pool(), store.lock_clock()),
            jobs: Jobs::new(store.pool(), store.lock_clock()),
            commands: Commands::new(store.pool(), store.seal(commands::PURPOSE)),
            restores: Restores::default(),
            rescue: Rescue::new(store.pool()),
            shares: Shares::of(&store),
            exports: Exports::of(&store),
            passkeys: Passkeys::new(&store, config.public_url.as_deref())?,
            notices: Notices::of(&store),
            check: Check::new(store.pool()),
            copy: SecondCopy::new(&store, None),
            outgoing: Outgoing::default(),
            heartbeat: None,
            drill: Drill::new(store.pool()),
            server_update: ServerUpdates::new(store.pool()),
            store,
            attempts: Attempts::default(),
            rescue_attempts: Attempts::default(),
            share_attempts: Attempts::default(),
            tickets: Tickets::default(),
            tls: config.tls,
            public_url: config.public_url.clone(),
            trusted_proxies: config.trusted_proxies.clone(),
            fingerprint: identity.map(Identity::fingerprint),
            pin: identity.map(|own| own.pin().to_owned()),
            agents: Agents::new(config.agents.clone()),
            program_downloads: Arc::new(Semaphore::new(MAX_PROGRAM_DOWNLOADS)),
            zips: Room::new(MAX_ZIPS, MAX_ZIPS - 1, 1),
            downloads: Room::new(DOWNLOAD_ROOM, DOWNLOAD_ROOM_OF_MEMBERS, DOWNLOAD_ROOM_EACH),
            lists: Room::new(MAX_LISTS, MAX_LISTS_OF_MEMBERS, MAX_LISTS_EACH),
            share_downloads: Room::new(
                MAX_SHARE_DOWNLOADS,
                MAX_SHARE_DOWNLOADS,
                MAX_SHARE_DOWNLOADS_EACH,
            ),
            share_room: Room::new(SHARE_ROOM, SHARE_ROOM, SHARE_ROOM_EACH),
            share_lists: Room::new(MAX_SHARE_LISTS, MAX_SHARE_LISTS, 1),
            share_zips: Room::new(MAX_SHARE_ZIPS, MAX_SHARE_ZIPS, MAX_SHARE_ZIPS_EACH),
            image_files: Places::default(),
            poll_hold: Duration::from_secs(25),
            stopping: watch::Sender::new(false),
            changes: watch::Sender::new(()),
            gone: watch::Sender::default(),
            browse_wait: Duration::from_secs(20),
            measure_wait: crate::measure::MEASURE_WAIT,
            stored: Mutex::default(),
            measured: Mutex::default(),
            sweeps: Mutex::default(),
            polls: Mutex::default(),
            paths: Mutex::default(),
            paces: Paces::default(),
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

    /// What a running backup just said. One per device, so dead runs leave nothing behind.
    pub fn heard(&self, of: RunOf, path: Option<String>, counted: Option<Counted>) {
        let limited = |number: u64| number.min(1 << 53);
        let heard = Heard {
            run: of.run,
            path: path.filter(|path| path.len() <= MAX_PATH_BYTES),
            counted: counted.map(|counted| Counted {
                files: limited(counted.files),
                bytes: limited(counted.bytes),
            }),
            at_ms: now_ms(),
        };
        locked(&self.paths).insert(of.device, heard);
    }

    pub fn forget_run(&self, of: RunOf) {
        locked(&self.paths).remove(&of.device);
    }

    /// Adds to a run what only memory knows. Only while it is running: its last progress may come
    /// in after its end.
    pub fn live(&self, run: &mut Run) {
        if run.state != RunState::Running {
            run.expected = None;
            return;
        }
        let paths = locked(&self.paths);
        let Some(heard) = paths
            .get(&run.device_id)
            .filter(|heard| heard.run == run.id)
        else {
            return;
        };
        run.current_path = heard.path.clone();
        // What the device counted is what is there now; the backup before is what was.
        if let Some(counted) = heard.counted {
            run.expected = Some(Expected {
                files: counted.files,
                bytes: counted.bytes,
                heard_ms: heard.at_ms,
            });
        } else if let Some(expected) = &mut run.expected {
            expected.heard_ms = heard.at_ms;
        }
    }

    /// Of a device that may not ask any more; what it asks for right now ends.
    pub fn forget_device(&self, device: i64) {
        self.gone.send_modify(|gone| {
            gone.insert(device);
        });
        locked(&self.paths).remove(&device);
        locked(&self.polls).remove(&device);
        locked(&self.bodies.devices).remove(&device);
        locked(&self.measured).remove(&device);
        self.restores.forget(device);
        self.rescue.forget(device);
    }

    /// Takes the access of a device away for good. Its token counts no more once this is written; what
    /// it was asked for and what it asks for right now ends then.
    pub async fn detach(&self, device: i64, now_ms: i64) -> Result<(), RestoreError> {
        // First: when this fails, the admin still sees that the device has its access.
        self.rescue.end(&self.commands, device, now_ms).await?;
        self.store.detach(device).await?;
        self.forget_device(device);
        self.commands.end_all(device, now_ms).await?;
        self.changes.send_replace(());
        Ok(())
    }

    /// What has to happen without anybody asking, until the server stops.
    pub async fn keep_house(&self) {
        let mut stopping = self.stopping.subscribe();
        while tokio::time::timeout(self.housekeeping, stopping.wait_for(|stop| *stop))
            .await
            .is_err()
        {
            self.store.release_ballast();
            if let Err(error) = self.store.keep_lock_clock(now_ms()).await {
                eprintln!("error: saving the clock of the lock period: {error}");
            }
            self.tidy(now_ms()).await;
            let mut stopped = self.stopping.subscribe();
            tokio::select! {
                () = self.clean() => {}
                _ = stopped.wait_for(|stop| *stop) => return,
            }
            self.store.keep_ballast().await;
        }
    }

    /// What looks at how things stand, beside [`App::keep_house`], until the server stops. A large
    /// store takes long to measure, and that must not hold up the end of silent runs.
    pub async fn watch_over(&self) {
        let mut stopping = self.stopping.subscribe();
        while tokio::time::timeout(self.housekeeping, stopping.wait_for(|stop| *stop))
            .await
            .is_err()
        {
            self.measure_daily().await;
            if let Err(error) = self.check.recheck(self.around(), false).await {
                eprintln!("error: looking at what is damaged again: {error}");
            }
            match self.commands.try_next(&self.store, now_ms()).await {
                Ok(true) => {
                    self.changes.send_replace(());
                }
                Ok(false) => {}
                Err(error) => eprintln!("error: trying out a restore: {error}"),
            }
            if let Err(error) = self.ask_weekly().await {
                eprintln!("error: asking a device for its folders: {error}");
            }
        }
    }

    /// Measures what the backups of each device take, beside the rest: a large one takes minutes.
    pub async fn measure_devices(&self) {
        let mut stopping = self.stopping.subscribe();
        while tokio::time::timeout(self.housekeeping, stopping.wait_for(|stop| *stop))
            .await
            .is_err()
        {
            if let Err(error) = self.measure_use(now_ms()).await {
                eprintln!("error: measuring the backups of a device: {error}");
            }
        }
    }

    /// One round of that.
    pub async fn measure_use(&self, now_ms: i64) -> Result<(), StoreError> {
        for of in self.store.unmeasured().await? {
            let last = locked(&self.measured).get(&of.device).copied();
            let rests = last
                .is_some_and(|(at, took)| at.elapsed() < (took * STORED_REST).min(MAX_USE_REST));
            if rests {
                continue;
            }
            let begin = Instant::now();
            let stop = || *self.stopping.borrow();
            let done = self.store.measure_device(&of, now_ms, stop).await;
            // Also after an error: what cannot be read now is not read again right away.
            locked(&self.measured).insert(of.device, (Instant::now(), begin.elapsed()));
            if !done? {
                break;
            }
        }
        Ok(())
    }

    /// The devices of a person, with the newer agent the server has for each.
    pub async fn devices(&self, who: Person, now_ms: i64) -> Result<Vec<Device>, UpdateError> {
        let mut devices = self.devices.list_of(who, now_ms).await?;
        let targets: HashMap<i64, Target> = self.devices.targets().await?.into_iter().collect();
        if targets.is_empty() {
            return Ok(devices);
        }
        let mut orders = self.commands.updates().await?;
        for device in &mut devices {
            let Some(target) = targets.get(&device.id) else {
                continue;
            };
            let offered = self.agents.offered_version(*target).await;
            let Some(version) = offered.filter(|it| is_newer(it, &device.agent_version)) else {
                continue;
            };
            // What came of an order for another version says nothing about this one.
            let order = orders
                .remove(&device.id)
                .filter(|(of, order)| *of == version || *order == UpdateOrder::Waiting)
                .map(|(_, order)| order);
            device.update = Some(AgentUpdate { version, order });
        }
        Ok(devices)
    }

    /// Orders the newer agent for a device.
    pub async fn order_update(&self, id: i64, now_ms: i64) -> Result<CommandStatus, UpdateError> {
        let devices = self.devices.list(now_ms).await?;
        let Some(device) = devices.into_iter().find(|device| device.id == id) else {
            return Err(DeviceError::Unknown.into());
        };
        let targets = self.devices.targets().await?;
        let Some((_, target)) = targets.into_iter().find(|(of, _)| *of == id) else {
            return Err(DeviceError::Unsupported.into());
        };
        let version = self.agents.signed_version(target).await?;
        let version = version
            .filter(|version| is_newer(version, &device.agent_version))
            .ok_or(JobsError::NoUpdate)?;
        Ok(self.commands.order_update(id, &version, now_ms).await?)
    }

    /// How the second copy stands, for the weekly report.
    pub async fn copy_figure(&self) -> CopyFigure {
        match self.copy.status(&self.store).await {
            Ok(status) if status.settings.target.is_none() => CopyFigure::Off,
            Ok(status) => CopyFigure::Kept {
                complete_ms: status.complete_at.map(|seconds| seconds * 1000),
                failing: status.error.is_some(),
            },
            Err(error) => {
                eprintln!("error: reading how the second copy stands: {error}");
                CopyFigure::Unknown
            }
        }
    }

    /// Reads the store through when that is due.
    pub async fn check_store(&self) {
        let mut stopping = self.stopping.subscribe();
        loop {
            tokio::select! {
                () = self.check.woken() => {}
                () = tokio::time::sleep(self.housekeeping) => {}
                _ = stopping.wait_for(|stop| *stop) => return,
            }
            // Ends by itself when the server stops, and notes how far it came.
            if let Err(error) = self.check.round(self.around()).await {
                eprintln!("error: checking the store: {error}");
            }
        }
    }

    /// Keeps the second copy up to date.
    pub async fn copy_store(&self) {
        let mut stopping = self.stopping.subscribe();
        loop {
            tokio::select! {
                () = self.copy.woken() => {}
                () = tokio::time::sleep(self.housekeeping) => {}
                _ = stopping.wait_for(|stop| *stop) => return,
            }
            let mut stopped = self.stopping.subscribe();
            // What was not noted is copied again after the restart.
            let round = tokio::select! {
                round = self.copy.round(&self.store, &self.outgoing, &self.stopping) => round,
                _ = stopped.wait_for(|stop| *stop) => return,
            };
            if let Err(error) = round {
                eprintln!("error: the second copy: {error}");
            }
        }
    }

    pub fn around(&self) -> Around<'_> {
        Around {
            store: &self.store,
            copy: &self.copy,
            out: &self.outgoing,
            stopping: &self.stopping,
        }
    }

    /// Tells the admin about trouble, beside everything else: a mail server may take a minute.
    pub async fn send_notices(&self) {
        let mut stopping = self.stopping.subscribe();
        while tokio::time::timeout(self.housekeeping, stopping.wait_for(|stop| *stop))
            .await
            .is_err()
        {
            let mut stopped = self.stopping.subscribe();
            // One that is cut off here is still in the outbox and goes out after the restart.
            tokio::select! {
                () = self.notify(now_ms()) => {}
                _ = stopped.wait_for(|stop| *stop) => {}
            }
        }
    }

    /// Asks for a newer version of the server while the admin wants that, right away when it is
    /// turned on.
    pub async fn look_for_versions(&self) {
        let mut stopping = self.stopping.subscribe();
        loop {
            tokio::select! {
                looked = self.server_update.look(&self.outgoing, now_ms()) => {
                    if let Err(error) = looked {
                        eprintln!("error: {error}");
                    }
                }
                _ = stopping.wait_for(|stop| *stop) => return,
            }
            tokio::select! {
                () = tokio::time::sleep(self.housekeeping) => {}
                () = self.server_update.turned_on.notified() => {}
                _ = stopping.wait_for(|stop| *stop) => return,
            }
        }
    }

    /// One round of the notices.
    pub async fn notify(&self, now_ms: i64) {
        let disk = match (self.store.free_bytes().await, self.store.disk_bytes().await) {
            (Ok(free), Ok(total)) => Some(Disk { free, total }),
            _ => None,
        };
        // First: what it notes may be something to tell.
        if let Err(error) = self.admin.note_abandoned(now_ms).await {
            eprintln!("error: noting a sign-in without its code: {error}");
        }
        if let Err(error) = self.notices.look(disk, now_ms).await {
            eprintln!("error: looking for something to tell: {error}");
        }
        let weekly = match self.notices.weekly_due(now_ms).await {
            Ok(None) => Ok(()),
            Ok(Some(due)) => {
                let copy = self.copy_figure().await;
                self.notices.report_week(due, copy, now_ms).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = weekly {
            eprintln!("error: writing the weekly report: {error}");
        }
        if let Err(error) = self.notices.deliver(&self.outgoing, now_ms).await {
            eprintln!("error: sending the notices: {error}");
        }
    }

    /// Deletes the snapshots no job keeps any more, and what belongs to none.
    pub async fn clean(&self) {
        // First, because retention waits for it: a computer whose files were just encrypted must
        // not lose its good backups. Fails without harm; those jobs keep everything meanwhile.
        if let Err(error) = self.store.compare_new().await {
            eprintln!("error: comparing the newest backups: {error}");
        }
        let gone = match self.forget_old().await {
            Ok(gone) => gone,
            Err(error) => {
                eprintln!("error: deleting old backups: {error}");
                locked(&self.sweeps).blocked = Some(SweepBlocked { snapshot_id: None });
                return;
            }
        };
        if !locked(&self.sweeps).due(&gone) {
            return;
        }
        let begin = Instant::now();
        let swept = self.store.sweep().await;
        let mut sweeps = locked(&self.sweeps);
        match &swept {
            // Nothing was looked at: the next round asks again.
            Ok(Sweep::CopyRunning) => return sweeps.put_off(WaitsFor::Copy, !gone.is_empty()),
            Ok(Sweep::Interrupted(_)) => {
                sweeps.complete = None;
                sweeps.put_off(WaitsFor::Backups, !gone.is_empty());
            }
            Ok(Sweep::Done(swept)) => {
                sweeps.complete = Some(Instant::now());
                sweeps.waiting = None;
                sweeps.blocked = None;
                if swept.chunks.objects + swept.pages.objects > 0 {
                    println!(
                        "deleted {} unused chunks and {} unused lists, {} bytes",
                        swept.chunks.objects,
                        swept.pages.objects,
                        swept.chunks.bytes + swept.pages.bytes
                    );
                    // Measured again as soon as the store has rested.
                    locked(&self.stored).newest = None;
                }
            }
            Err(StoreError::Stopping) => return,
            Err(error) => {
                eprintln!("error: nothing can be deleted: {error}");
                sweeps.blocked = Some(SweepBlocked {
                    snapshot_id: error.blocking_snapshot(),
                });
            }
        }
        // One that was interrupted has not shown yet whether the deleting helped.
        if !matches!(swept, Ok(Sweep::Interrupted(_))) {
            sweeps.tried = gone;
        }
        sweeps.last = Some((Instant::now(), begin.elapsed()));
    }

    /// Names the deleted snapshots that wait for a sweep.
    async fn forget_old(&self) -> Result<Vec<i64>, StoreError> {
        self.store.retain(now_ms()).await?;
        self.store.drop_gone().await?;
        self.store.unswept().await
    }

    /// Why no space comes back at the moment.
    pub fn sweep_blocked(&self) -> Option<SweepBlocked> {
        locked(&self.sweeps).blocked.clone()
    }

    pub async fn tidy(&self, now_ms: i64) {
        self.exports.tidy(now_ms);
        let timeout_ms = i64::try_from(RUN_TIMEOUT_SECONDS * 1000).unwrap_or(i64::MAX);
        if let Err(error) = self.store.fail_runs(now_ms - timeout_ms).await {
            eprintln!("error: ending silent runs: {error}");
        }
        match self.store.fail_stalled(now_ms - STALLED_MS).await {
            Ok(ended) => {
                for RunOf { device, run } in ended {
                    eprintln!("run {run} of device {device} ended: no data for six hours");
                }
            }
            Err(error) => eprintln!("error: ending runs without data: {error}"),
        }
        if let Err(error) = self.store.forget_broken(now_ms - BROKEN_LIFE_MS).await {
            eprintln!("error: forgetting runs that broke off: {error}");
        }
        match self.devices.end_pauses(now_ms).await {
            Ok(true) => {
                self.changes.send_replace(());
            }
            Ok(false) => {}
            Err(error) => eprintln!("error: ending the pauses that are over: {error}"),
        }
        if let Err(error) = self.commands.tidy(now_ms).await {
            eprintln!("error: withdrawing old commands: {error}");
        }
        if let Err(error) = self.rescue.tidy(&self.commands, now_ms).await {
            eprintln!("error: ending the access of boot sticks: {error}");
        }
        if let Err(error) = self.shares.tidy(now_ms).await {
            eprintln!("error: forgetting the links to files that expired: {error}");
        }
        if let Err(error) = self.activity.tidy(now_ms).await {
            eprintln!("error: forgetting what happened long ago: {error}");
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
            tokio::spawn(async move { app.measure().await });
        }
        stored.bytes
    }

    /// Looks at every file of the store. Whoever calls this has set `measuring`.
    async fn measure(&self) {
        let begin = Instant::now();
        let stopping = self.stopping.subscribe();
        let result = self.store.stored_bytes(move || *stopping.borrow()).await;
        let bytes = {
            let mut stored = locked(&self.stored);
            stored.measuring = false;
            stored.measured = Some(Instant::now());
            stored.took = begin.elapsed();
            match result {
                Ok(Some(bytes)) => stored.bytes = Some(bytes),
                Ok(None) => return,
                Err(error) => return eprintln!("error: measuring the store: {error}"),
            }
            stored.bytes
        };
        let free = self.store.free_bytes().await.ok();
        let noted = self.store.note_storage(now_ms(), bytes.unwrap_or(0), free);
        if let Err(error) = noted.await {
            eprintln!("error: noting the size of the store: {error}");
        }
    }

    /// The statistics need a value a day, also when nobody opens the web interface.
    async fn measure_daily(&self) {
        match self.store.storage_noted_since(now_ms() - NOTED_MS).await {
            Ok(false) => {}
            Ok(true) => return,
            Err(error) => return eprintln!("error: reading the size of the store: {error}"),
        }
        {
            let mut stored = locked(&self.stored);
            let rested = stored
                .measured
                .is_none_or(|at| at.elapsed() > stored.took * STORED_REST);
            if stored.measuring || !rested {
                return;
            }
            stored.measuring = true;
        }
        self.measure().await;
    }

    /// Asks a device what lies in a folder and waits for the answer.
    pub async fn browse(&self, device: i64, path: Option<String>) -> Result<Browsed, JobsError> {
        let browsing = self.commands.order_browse(device, path, now_ms()).await?;
        Ok(self.answered(browsing).await)
    }

    /// Asks a device which programs lie in its hook folder: the folder first, then the programs.
    pub async fn hooks(&self, device: i64) -> Result<Browsed, JobsError> {
        let browsing = self.commands.order_hooks(device, now_ms()).await?;
        Ok(self.answered(browsing).await)
    }

    /// Asks a device for its disks.
    pub async fn disks(&self, device: i64) -> Result<Disks, JobsError> {
        let asking = self.commands.order_disks(device, now_ms()).await?;
        Ok(match self.answer_to(asking).await {
            Some(CommandResult::Disks { disks }) => Disks::Listed(DiskList { disks }),
            Some(_) => Disks::Refused,
            None => Disks::Silent,
        })
    }

    /// Asks a device for the folders and drives worth a backup, and keeps what it says. `None` when
    /// it said nothing in time.
    pub async fn ask_folders(&self, device: i64) -> Result<Option<Suggestions>, JobsError> {
        let browsing = self.commands.order_folders(device, now_ms()).await?;
        let Some(CommandResult::Folders { folders, drives }) = self.answer_to(browsing).await
        else {
            return Ok(None);
        };
        self.commands
            .keep_folders(device, folders, drives, now_ms())
            .await?;
        self.commands.suggestions(device).await.map(Some)
    }

    /// One device a round, once a week each: what is not covered by any backup should come up
    /// without anybody asking.
    async fn ask_weekly(&self) -> Result<(), JobsError> {
        let Some(device) = self.commands.next_to_ask(now_ms()).await? else {
            return Ok(());
        };
        match self.ask_folders(device).await {
            // It was removed, or went back to an older agent.
            Err(JobsError::Unknown | JobsError::Unsupported) => Ok(()),
            asked => asked.map(drop),
        }
    }

    async fn answered(&self, browsing: Browsing<'_>) -> Browsed {
        match self.answer_to(browsing).await {
            Some(CommandResult::Browsed { entries, more }) => Browsed::Folder(entries, more),
            Some(_) => Browsed::Refused,
            None => Browsed::Silent,
        }
    }

    async fn answer_to(&self, mut browsing: Browsing<'_>) -> Option<CommandResult> {
        self.changes.send_replace(());
        let mut stopping = self.stopping.subscribe();
        tokio::select! {
            answer = tokio::time::timeout(self.browse_wait, browsing.answer()) => {
                answer.ok().flatten()
            }
            _ = stopping.wait_for(|stop| *stop) => None,
        }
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

    async fn has_place(bodies: &Bodies, device: i64, bytes: u64) -> Option<impl Send> {
        let wait = Duration::from_millis(50);
        tokio::time::timeout(wait, bodies.place(device, bytes))
            .await
            .ok()
            .flatten()
    }

    #[test]
    fn a_blocked_sweep_rests_until_something_else_is_deleted() {
        let mut sweeps = Sweeps {
            last: Some((Instant::now(), Duration::ZERO)),
            blocked: Some(SweepBlocked { snapshot_id: None }),
            tried: vec![1],
            ..Sweeps::default()
        };
        assert!(!sweeps.due(&[1]), "that one has been tried");
        assert!(sweeps.due(&[1, 2]));
        assert!(!sweeps.due(&[]));
        sweeps.blocked = None;
        assert!(sweeps.due(&[1]));
    }

    #[test]
    fn a_sweep_that_never_gets_its_turn_names_what_it_waits_for() {
        let waited = |by: &[WaitsFor]| {
            let mut sweeps = Sweeps::default();
            for by in by {
                sweeps.put_off(*by, true);
            }
            sweeps.waiting.unwrap().1.reason()
        };
        let backups = waited(&[WaitsFor::Backups, WaitsFor::Backups]);
        assert!(backups.contains("backups") && !backups.contains("copy"));
        let copy = waited(&[WaitsFor::Copy, WaitsFor::Copy]);
        assert!(copy.contains("second copy") && !copy.contains("backups"));
        for both in [
            [WaitsFor::Copy, WaitsFor::Backups],
            [WaitsFor::Backups, WaitsFor::Copy],
        ] {
            let both = waited(&both);
            assert!(both.contains("second copy") && both.contains("backups"));
        }
    }

    #[tokio::test]
    async fn no_device_takes_the_places_of_the_others() {
        const CHUNK: u64 = 4 * 1024 * 1024;
        let each = BODY_ROOM_EACH as u64 * 1024 / CHUNK;
        let devices = (BODY_ROOM / BODY_ROOM_EACH) as i64;
        let bodies = Bodies::new();
        let mut held = Vec::new();
        for _ in 0..each {
            held.push(has_place(&bodies, 1, CHUNK).await.unwrap());
        }
        assert!(has_place(&bodies, 1, 1).await.is_none());
        for device in 2..=devices {
            for _ in 0..each {
                held.push(has_place(&bodies, device, CHUNK).await.unwrap());
            }
        }
        assert!(has_place(&bodies, devices + 1, 1).await.is_none());
        held.clear();
        assert!(has_place(&bodies, devices + 1, CHUNK).await.is_some());
    }

    #[tokio::test]
    async fn a_large_body_takes_no_room_of_the_others() {
        let bodies = Bodies::new();
        let large = has_place(&bodies, 1, LARGE_BODY_BYTES + 1).await;
        assert!(large.is_some());
        assert!(has_place(&bodies, 2, LARGE_BODY_BYTES + 1).await.is_none());
        assert!(has_place(&bodies, 1, LARGE_BODY_BYTES).await.is_some());
    }
}
