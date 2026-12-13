//! The agent and the real server together: what is backed up must come back with its contents,
//! names and times.

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hangar_backup_protocol::admin::Run;
use hangar_backup_protocol::{BackupKind, EntryKind, Invite, JobSettings, Retention, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::serve;
use hangar_backup_server::store::Store;
use hangar_backup_server::tls::Identity;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

mod support;
use support::{settings, Agent, TempDir};

struct Server {
    app: Arc<App>,
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

impl Server {
    /// `address` with port 0 takes any free port.
    async fn start(root: &Path, address: &str) -> Self {
        let config = Config {
            address: address.parse().unwrap(),
            data: root.join("server/data"),
            config: root.join("server/config"),
            tls: true,
            public_url: None,
        };
        let store = Store::open(&config.data, &config.config).await.unwrap();
        let identity = Identity::load_or_make(&config.config).unwrap();
        let listener = TcpListener::bind(config.address).await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut app = App::new(store, &config, Some(identity.fingerprint()))
            .await
            .unwrap();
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

    async fn stop(self) {
        let _ = self.stop.send(());
        self.running.await.unwrap();
        let app = Arc::try_unwrap(self.app).map_err(|_| "still shared");
        app.unwrap().store.close().await;
    }

    async fn connect(&self, root: &Path) {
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
            false,
        )
        .await
        .unwrap();
    }

    async fn job(&self, paths: Vec<String>, excludes: Vec<String>) -> i64 {
        let device = self.app.devices.list(0).await.unwrap()[0].id;
        let settings = JobSettings {
            name: "Test".into(),
            enabled: true,
            paths,
            excludes,
            schedules: Vec::new(),
            retention: Retention::default(),
        };
        let job = self.app.jobs.create(device, settings).await.unwrap().id;
        self.app.changes.send_replace(());
        job
    }

    async fn order(&self, job: i64) {
        let kind = BackupKind::Full;
        self.app.jobs.order_run(job, kind, now_ms()).await.unwrap();
        self.app.changes.send_replace(());
    }

    /// The newest run once `count` runs have ended.
    async fn ended(&self, count: usize) -> Run {
        for _ in 0..600 {
            let runs = self.app.jobs.runs(Default::default()).await.unwrap();
            if runs.len() == count && runs.iter().all(|run| run.state != RunState::Running) {
                return runs[0].clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("run {count} did not end");
    }

    /// Everything a snapshot holds, read back chunk by chunk.
    async fn restore(&self, snapshot: i64) -> BTreeMap<String, Thing> {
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
struct Thing {
    /// `None` for a folder, the target for a link.
    content: Option<Vec<u8>>,
    modified_ns: i64,
    mode: Option<u32>,
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// What lies on the disk, read independently of the agent.
fn on_disk(folder: &Path, name: &str, things: &mut BTreeMap<String, Thing>) {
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
fn noise(len: usize, mut state: u64) -> Vec<u8> {
    let next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
    };
    std::iter::repeat_with(next).take(len).collect()
}

fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Files of every kind that has gone wrong in some backup program before.
fn make_tree(root: &Path) {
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

fn chunk_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for folder in fs::read_dir(root.join("server/data/chunks")).unwrap() {
        for file in fs::read_dir(folder.unwrap().path()).unwrap() {
            files.push(file.unwrap().path());
        }
    }
    files
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_backup_comes_back_and_heals_damage() {
    let dir = TempDir::new("real");
    let root = dir.path();
    let source = root.join("source");
    make_tree(&source);
    write(&source.join("a/skipped.tmp"), b"excluded");
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], vec!["*.tmp".into()]).await;

    server.order(job).await;
    let first = server.ended(1).await;
    assert_eq!(first.state, RunState::Succeeded);
    let mut expected = BTreeMap::new();
    on_disk(&source, &path, &mut expected);
    assert!(expected.remove(&format!("{path}/a/skipped.tmp")).is_some());
    let restored = server.restore(first.id).await;
    let names = |things: &BTreeMap<String, Thing>| things.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&restored), names(&expected));
    for (name, thing) in &expected {
        assert!(restored[name] == *thing, "{name} came back differently");
    }
    let folders = expected.values().filter(|t| t.content.is_none()).count();
    assert_eq!(first.stats.folders, folders as u64);
    assert_eq!(first.stats.files, (expected.len() - folders) as u64);
    // The copy travels once.
    assert!(first.stats.bytes > 18_000_000 && first.stats.bytes_uploaded < 10_000_000);

    // Nothing changed, so nothing travels, except what got damaged on the server.
    let damaged = chunk_files(root)
        .into_iter()
        .max_by_key(|file| file.metadata().unwrap().len())
        .unwrap();
    server.order(job).await;
    assert_eq!(server.ended(2).await.stats.bytes_uploaded, 0);
    let mut bytes = fs::read(&damaged).unwrap();
    bytes[1000] ^= 1;
    fs::write(&damaged, bytes).unwrap();
    server.order(job).await;
    let third = server.ended(3).await;
    assert_eq!(third.state, RunState::Succeeded);
    assert!(third.stats.bytes_uploaded > 0);
    assert!(server.restore(first.id).await == expected, "healed as well");

    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_restarts_during_a_run_costs_only_that_run() {
    let dir = TempDir::new("real-restart");
    let root = dir.path();
    let source = root.join("source");
    for n in 0..12 {
        write(&source.join(format!("{n}.bin")), &noise(5_000_000, n + 1));
    }
    let server = Server::start(root, "127.0.0.1:0").await;
    let address = server.address.to_string();
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], Vec::new()).await;
    server.order(job).await;
    while chunk_files(root).len() < 5 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    server.stop().await;

    let server = Server::start(root, &address).await;
    assert_eq!(server.ended(1).await.state, RunState::Failed);
    server.order(job).await;
    let second = server.ended(2).await;
    assert_eq!(second.state, RunState::Succeeded);
    assert!(second.stats.bytes_uploaded < second.stats.bytes);
    let mut expected = BTreeMap::new();
    on_disk(&source, &path, &mut expected);
    assert!(server.restore(second.id).await == expected);
    agent.stop().await.unwrap();
    server.stop().await;
}
