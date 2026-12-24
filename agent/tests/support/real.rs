//! The real server, and files to back up with what is expected of them afterwards.

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hangar_backup_protocol::admin::{ImageRestoreRequest, RestoreRequest, Run};
use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::image::Block;
use hangar_backup_protocol::{
    BackupKind, EntryKind, ImageSettings, Invite, JobSettings, Method, Retention, RunState,
    Schedule,
};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::jobs::JobsError;
use hangar_backup_server::serve;
use hangar_backup_server::store::Store;
use hangar_backup_server::tls::Identity;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use super::settings;

pub struct Server {
    pub app: Arc<App>,
    pub address: SocketAddr,
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

impl Server {
    /// `address` with port 0 takes any free port.
    pub async fn start(root: &Path, address: &str) -> Self {
        Self::start_with(root, address, None, false).await
    }

    /// With another number of bytes that stay free on the disk, for a disk that is really small.
    /// Like the server's own program, it keeps room back for a full disk.
    pub async fn start_leaving(root: &Path, address: &str, reserve: Option<u64>) -> Self {
        Self::start_with(root, address, reserve, true).await
    }

    async fn start_with(root: &Path, address: &str, reserve: Option<u64>, ballast: bool) -> Self {
        let config = Config {
            address: address.parse().unwrap(),
            data: root.join("server/data"),
            config: root.join("server/config"),
            tls: true,
            public_url: None,
            agents: None,
            trusted_proxies: Default::default(),
        };
        let mut store = Store::open(&config.data, &config.config).await.unwrap();
        if let Some(reserve) = reserve {
            store.set_reserve(reserve);
        }
        if ballast {
            store.set_ballast(hangar_backup_server::store::BALLAST_BYTES);
            store.keep_ballast().await;
        }
        let identity = Identity::load_or_make(&config.config).unwrap();
        // A server that starts again on the port of the one before may find it still held, by
        // connections that are closing or by another test that was given it for a moment.
        let mut tries = 0;
        let listener = loop {
            match TcpListener::bind(config.address).await {
                Ok(listener) => break listener,
                Err(error) if tries == 600 => panic!("{}: {error}", config.address),
                Err(_) => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        let address = listener.local_addr().unwrap();
        let mut app = App::new(store, &config, Some(&identity)).await.unwrap();
        // Shorter than the agent in a test waits for an answer.
        app.poll_hold = Duration::from_secs(2);
        let app = Arc::new(app);
        let (stop, stopped) = oneshot::channel::<()>();
        let running = tokio::spawn({
            let app = app.clone();
            let tls = identity.server_config().unwrap();
            async move {
                serve::serve(app, listener, Some(tls), async {
                    let _ = stopped.await;
                })
                .await;
            }
        });
        Self {
            app,
            address,
            stop,
            running,
        }
    }

    pub async fn stop(self) {
        let _ = self.stop.send(());
        self.running.await.unwrap();
        let app = Arc::try_unwrap(self.app).map_err(|_| "still shared");
        app.unwrap().store.close().await;
    }

    pub async fn connect(&self, root: &Path) {
        self.invite(root, false).await;
    }

    /// Instead of the server the agent had before.
    pub async fn connect_again(&self, root: &Path) {
        self.invite(root, true).await;
    }

    async fn invite(&self, root: &Path, replace: bool) {
        let (code, _) = self.app.devices.invite(now_ms()).await.unwrap();
        let invite = Invite {
            address: format!("https://{}", self.address),
            code: code.to_string(),
            fingerprint: self.app.fingerprint,
        };
        hangar_backup_agent::connect(
            &settings(&root.join("agent")),
            &invite.to_string(),
            Some("Test"),
            replace,
        )
        .await
        .unwrap();
    }

    pub async fn job(&self, paths: Vec<String>, excludes: Vec<String>) -> i64 {
        self.job_of(Method::Incremental, paths, excludes).await
    }

    pub async fn job_of(&self, method: Method, paths: Vec<String>, excludes: Vec<String>) -> i64 {
        let device = self.app.devices.list(0).await.unwrap()[0].id;
        let settings = JobSettings {
            name: "Test".into(),
            enabled: true,
            method,
            paths,
            excludes,
            schedules: Vec::new(),
            retention: Retention::default(),
            image: None,
            hooks: None,
            on_connect: None,
        };
        let job = self.app.jobs.create(device, settings).await.unwrap().id;
        self.app.changes.send_replace(());
        job
    }

    /// A job that backs up the image of `source`. The server gives it only to a device whose agent
    /// has said that it can read one, which it does with its first poll.
    pub async fn image_job(&self, source: &str) -> i64 {
        let device = self.app.devices.list(0).await.unwrap()[0].id;
        let settings = JobSettings {
            name: "Image".into(),
            enabled: true,
            method: Method::Incremental,
            paths: Vec::new(),
            excludes: Vec::new(),
            schedules: Vec::new(),
            retention: Retention::default(),
            image: Some(ImageSettings {
                source: source.into(),
                disk: None,
            }),
            hooks: None,
            on_connect: None,
        };
        for _ in 0..200 {
            match self.app.jobs.create(device, settings.clone()).await {
                Ok(job) => {
                    self.app.changes.send_replace(());
                    return job.id;
                }
                Err(JobsError::Unsupported) => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(error) => panic!("{error}"),
            }
        }
        panic!("the agent never said that it can read images");
    }

    /// Has the agent write the image of a snapshot to `target`.
    pub async fn order_image_restore(&self, snapshot: i64, target: &str, overwrite: bool) -> i64 {
        let request = ImageRestoreRequest {
            disk: None,
            device_id: None,
            target: target.into(),
            overwrite,
        };
        let ordered = self
            .app
            .commands
            .order_image_restore(snapshot, request, now_ms());
        let id = ordered.await.unwrap().id;
        self.app.changes.send_replace(());
        id
    }

    /// The image of a snapshot, put together from the server's own blocks.
    pub async fn read_image(&self, snapshot: i64) -> Vec<u8> {
        let mut image = Vec::new();
        let mut page = 0;
        while let Some(listed) = self.app.store.image_page(snapshot, page).await.unwrap() {
            for (block, len) in listed.blocks.iter().zip(listed.lengths()) {
                match block {
                    Block::Zero => image.resize(image.len() + len as usize, 0),
                    Block::Chunk(id) => image.extend(self.app.store.chunk(*id).await.unwrap()),
                }
            }
            page += 1;
        }
        image
    }

    /// Every day at midnight by the clock of this computer.
    pub async fn schedule(&self, job: i64, kind: BackupKind) {
        let jobs = self.app.jobs.list().await.unwrap();
        let mut settings = jobs
            .into_iter()
            .find(|known| known.id == job)
            .unwrap()
            .settings;
        settings.schedules = vec![Schedule {
            kind,
            weekdays: (0..7).collect(),
            minute: 0,
        }];
        self.app.jobs.change(job, &settings).await.unwrap();
        self.app.changes.send_replace(());
    }

    pub async fn order(&self, job: i64) {
        self.order_kind(job, BackupKind::Full).await;
    }

    pub async fn order_kind(&self, job: i64, kind: BackupKind) {
        let now = now_ms();
        self.app.commands.order_run(job, kind, now).await.unwrap();
        self.app.changes.send_replace(());
    }

    /// The newest run once `count` runs have ended.
    pub async fn ended(&self, count: usize) -> Run {
        // Three minutes: WSL reaching into a Windows drive is slow.
        for _ in 0..3600 {
            let runs = self.app.jobs.runs(Default::default()).await.unwrap();
            if runs.len() == count && runs.iter().all(|run| run.state != RunState::Running) {
                return runs[0].clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("run {count} did not end");
    }

    /// Backs the job up this way and returns the run.
    pub async fn back_up_kind(&self, job: i64, kind: BackupKind) -> Run {
        let before = self.app.jobs.runs(Default::default()).await.unwrap().len();
        self.order_kind(job, kind).await;
        self.ended(before + 1).await
    }

    /// Backs the job up and returns the snapshot.
    pub async fn back_up(&self, job: i64) -> i64 {
        let before = self.app.jobs.runs(Default::default()).await.unwrap().len();
        self.order(job).await;
        let run = self.ended(before + 1).await;
        assert!(run.state.has_snapshot(), "{:?}", run.state);
        run.id
    }

    /// Has the agent restore something.
    pub async fn order_restore(&self, snapshot: i64, request: RestoreRequest) -> i64 {
        let ordered = self.app.commands.order_restore(snapshot, request, now_ms());
        let id = ordered.await.unwrap().id;
        self.app.changes.send_replace(());
        id
    }

    pub async fn answer(&self, command: i64) -> CommandResult {
        for _ in 0..600 {
            if let Some(result) = self.app.commands.status(command).await.unwrap().result {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("command {command} was not answered");
    }

    /// Everything a snapshot holds, read back chunk by chunk.
    pub async fn read_back(&self, snapshot: i64) -> BTreeMap<String, Thing> {
        let mut things = BTreeMap::new();
        let mut page = 0;
        while let Some(entries) = self.app.store.page(snapshot, page).await.unwrap() {
            for entry in entries {
                let content = match entry.kind {
                    EntryKind::Directory => None,
                    EntryKind::Symlink { target, .. } => Some(target.into_bytes()),
                    EntryKind::File { size, chunks } => {
                        let mut content = Vec::new();
                        for chunk in chunks {
                            content.extend(self.app.store.chunk(chunk.id).await.unwrap());
                        }
                        assert_eq!(content.len() as u64, size);
                        Some(content)
                    }
                };
                let thing = Thing {
                    content,
                    modified_ns: entry.modified_ns,
                    mode: entry.mode,
                };
                assert!(things.insert(entry.path, thing).is_none(), "named twice");
            }
            page += 1;
        }
        things
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Thing {
    /// `None` for a folder, the target for a link.
    pub content: Option<Vec<u8>>,
    pub modified_ns: i64,
    pub mode: Option<u32>,
}

pub fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// What lies on the disk, read independently of the agent.
pub fn on_disk(folder: &Path, name: &str, things: &mut BTreeMap<String, Thing>) {
    let meta = fs::symlink_metadata(folder).unwrap();
    let content = if meta.is_symlink() {
        let target = fs::read_link(folder).unwrap();
        Some(target.to_str().unwrap().as_bytes().to_vec())
    } else if meta.is_dir() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{name}/{}", entry.file_name().to_str().unwrap());
            on_disk(&entry.path(), &name, things);
        }
        None
    } else {
        Some(fs::read(folder).unwrap())
    };
    let since = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
    #[cfg(unix)]
    let mode = Some(std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777);
    #[cfg(not(unix))]
    let mode = None;
    let thing = Thing {
        content,
        modified_ns: i64::try_from(since.as_nanos()).unwrap(),
        mode,
    };
    things.insert(name.to_owned(), thing);
}

/// Bytes that neither compress nor repeat.
pub fn noise(len: usize, mut state: u64) -> Vec<u8> {
    let next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
    };
    std::iter::repeat_with(next).take(len).collect()
}

pub fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Files of every kind that has gone wrong in some backup program before.
pub fn make_tree(root: &Path) {
    let large = noise(9_000_000, 1);
    write(&root.join("large.bin"), &large);
    write(&root.join("copy of large.bin"), &large);
    write(&root.join("empty"), b"");
    write(&root.join("Ä ö ß 漢字 🙂.txt"), b"names");
    write(&root.join("a/b/c/deep.txt"), b"deep");
    write(&root.join("a b/space"), b"order");
    write(&root.join("a.txt"), b"order");
    write(&root.join("one chunk"), &noise(200_000, 2));
    for n in 0..300 {
        write(
            &root.join(format!("many/{n}.txt")),
            format!("file {n}").as_bytes(),
        );
    }
    fs::create_dir_all(root.join("empty folder/inside")).unwrap();
    let old = UNIX_EPOCH + Duration::new(1_000_000_000, 123_456_700);
    let file = fs::File::options()
        .write(true)
        .open(root.join("a.txt"))
        .unwrap();
    file.set_modified(old).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        symlink("a/b", root.join("link")).unwrap();
        symlink("/nowhere", root.join("dangling")).unwrap();
        fs::set_permissions(root.join("empty"), fs::Permissions::from_mode(0o640)).unwrap();
    }
}

pub fn chunk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for folder in fs::read_dir(root.join("server/data/chunks")).unwrap() {
        for file in fs::read_dir(folder.unwrap().path()).unwrap() {
            files.push(file.unwrap().path());
        }
    }
    files
}
