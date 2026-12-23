//! The store without a network: folders, a job straight in the database, and whole backups.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::{
    BackupKind, ChunkId, ChunkRef, Entry, EntryKind, RunState, RunStats, Trigger,
};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::copy::SecondCopy;
use hangar_backup_server::proxies::TrustedProxies;
use hangar_backup_server::store::{NewRun, RunOf, Store, StoreError, Stored, Sweep, KEY_FILE};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

pub const DATABASE: &str = "hangar-backup.db";

/// The data and config folder of one test, empty.
pub struct Folders(pub PathBuf);

impl Folders {
    pub fn new(test: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/store")
            .join(test);
        let _ = fs::remove_dir_all(&root);
        Self(root)
    }

    pub fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    pub fn config(&self) -> PathBuf {
        self.0.join("config")
    }

    pub fn key_file(&self) -> PathBuf {
        self.config().join(KEY_FILE)
    }

    pub async fn open(&self) -> Result<Store, StoreError> {
        Store::open(&self.data(), &self.config()).await
    }

    /// Encrypted files below `chunks` or `pages`.
    pub fn files(&self, kind: &str) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for folder in fs::read_dir(self.data().join(kind)).unwrap() {
            for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                files.push(file.unwrap().path());
            }
        }
        files
    }
}

pub fn file(path: &str, contents: &[&[u8]]) -> Entry {
    let chunks: Vec<ChunkRef> = contents
        .iter()
        .map(|bytes| ChunkRef {
            id: ChunkId::of(bytes),
            len: u32::try_from(bytes.len()).unwrap(),
        })
        .collect();
    Entry {
        path: path.into(),
        kind: EntryKind::File {
            size: chunks.iter().map(|chunk| u64::from(chunk.len)).sum(),
            chunks,
        },
        modified_ns: 1_700_000_000_123_456_789,
        changed_ns: Some(1_700_000_000_123_456_789),
        mode: Some(0o640),
        uid: Some(1000),
        gid: Some(100),
        readonly: false,
        hidden: false,
        system: false,
    }
}

/// The database behind the store's back.
pub async fn connect(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

pub async fn put(store: &Store, run: RunOf, plain: &[u8]) -> Result<Stored, StoreError> {
    store
        .put_chunk(run, ChunkId::of(plain), plain.to_vec())
        .await
}

/// A device with one job, straight into the database.
pub async fn add_job(store: &Store, token: u8) -> NewRun {
    let device: i64 = sqlx::query_scalar(
        "INSERT INTO devices (name, platform, os_version, agent_version, token_hash, enrolled_ms)
         VALUES ('d', 'linux', '1', '1', ?, 0) RETURNING id",
    )
    .bind([token; 32].as_slice())
    .fetch_one(&store.pool())
    .await
    .unwrap();
    let job: i64 = sqlx::query_scalar(
        r#"INSERT INTO jobs (device_id, settings) VALUES (?, '{"name":"j","enabled":true,
           "method":"incremental","paths":["/"],"excludes":[],"schedules":[],
           "retention":{"keep_last":null,"keep_days":null}}') RETURNING id"#,
    )
    .bind(device)
    .fetch_one(&store.pool())
    .await
    .unwrap();
    NewRun {
        device,
        job,
        kind: BackupKind::Full,
        trigger: Trigger::Manual,
    }
}

pub async fn start(store: &Store, new: NewRun) -> RunOf {
    RunOf {
        device: new.device,
        run: store.start_run(new, None).await.unwrap().run_id,
    }
}

pub fn end(state: RunState, pages: u32) -> FinishRun {
    FinishRun {
        state,
        pages,
        stats: RunStats::default(),
        warnings: Vec::new(),
        message: None,
    }
}

/// The folders above the files, which a list has to name.
pub fn home() -> Vec<Entry> {
    ["/", "/home", "/home/me"].map(folder).into()
}

/// Stores one file per content and returns the snapshot.
pub async fn back_up(store: &Store, job: NewRun, contents: &[&[u8]]) -> i64 {
    let run = start(store, job).await;
    let mut entries = home();
    for (index, content) in contents.iter().enumerate() {
        put(store, run, content).await.unwrap();
        entries.push(file(&format!("/home/me/{index:05}.txt"), &[content]));
    }
    store.put_page(run, 0, entries).await.unwrap();
    let succeeded = end(RunState::Succeeded, 1);
    store.finish_run(run, succeeded).await.unwrap();
    run.run
}

pub async fn read_back(store: &Store, snapshot: i64) -> Vec<Vec<u8>> {
    let mut contents = Vec::new();
    for entry in store.page(snapshot, 0).await.unwrap().unwrap() {
        let EntryKind::File { chunks, .. } = entry.kind else {
            continue;
        };
        let mut content = Vec::new();
        for chunk in chunks {
            content.extend(store.chunk(chunk.id).await.unwrap());
        }
        contents.push(content);
    }
    contents
}

pub fn done(sweep: Sweep) -> (u64, u64) {
    match sweep {
        Sweep::Done(swept) => (swept.chunks.objects, swept.pages.objects),
        other => panic!("{other:?}"),
    }
}

pub fn folder(path: &str) -> Entry {
    Entry {
        kind: EntryKind::Directory,
        ..file(path, &[])
    }
}

/// The server over these folders, without a network and with nothing going on by itself.
pub async fn app(folders: &Folders) -> Arc<App> {
    app_with_copy(folders, None).await
}

/// The same with a folder for the second copy.
pub async fn app_with_copy(folders: &Folders, copy: Option<PathBuf>) -> Arc<App> {
    let config = Config {
        address: "127.0.0.1:0".parse().unwrap(),
        data: folders.data(),
        config: folders.config(),
        tls: false,
        public_url: None,
        agents: None,
        trusted_proxies: TrustedProxies::default(),
    };
    let store = folders.open().await.unwrap();
    let mut app = App::new(store, &config, None).await.unwrap();
    let copy = copy.map(|folder| config.copy_at(folder));
    app.copy = SecondCopy::new(&app.store, copy);
    Arc::new(app)
}

pub async fn keep_last(app: &App, job: i64, count: u32) {
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.retention.keep_last', ?) WHERE id = ?",
    )
    .bind(count)
    .bind(job)
    .execute(&app.store.pool())
    .await
    .unwrap();
}

/// Moves every run of the job back by `days`: `keep_last` lets nothing go that is younger than
/// two weeks.
pub async fn age(app: &App, job: i64, days: i64) {
    sqlx::query("UPDATE runs SET started_ms = started_ms - ? WHERE job_id = ?")
        .bind(days * 24 * 60 * 60 * 1000)
        .bind(job)
        .execute(&app.store.pool())
        .await
        .unwrap();
}

pub async fn close(app: Arc<App>) {
    let app = Arc::into_inner(app).expect("nobody else has it");
    app.store.close().await;
}

/// Puts a link to a folder in the place of `link`: a junction on Windows, which needs no rights.
pub fn link_folder(link: &Path, target: &Path) {
    let target = fs::canonicalize(target).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let target = target
            .to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(std::path::absolute(link).unwrap())
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}

/// Every file below a folder with its bytes, by its path with `/`.
pub fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, folder: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                files.insert(name.replace('\\', "/"), fs::read(&path).unwrap());
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

pub async fn left(app: &App) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1 ORDER BY id")
        .fetch_all(&app.store.pool())
        .await
        .unwrap()
}
