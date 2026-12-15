//! The store without a network: folders, a job straight in the database, and whole backups.

use std::fs;
use std::path::{Path, PathBuf};

use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::{
    BackupKind, ChunkId, ChunkRef, Entry, EntryKind, RunState, RunStats, Trigger,
};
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
        r#"INSERT INTO jobs (device_id, settings) VALUES (?, '{"paths":["/"]}') RETURNING id"#,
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
