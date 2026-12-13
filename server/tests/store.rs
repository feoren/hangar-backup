//! The store as the routes will use it: a run stores chunks and pages, a snapshot reads back, the
//! sweep deletes the rest.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind, RunState};
use hangar_backup_server::store::{
    KeyError, ObjectError, Store, StoreError, Stored, Sweep, KEY_FILE,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

const DATABASE: &str = "hangar-backup.db";

/// The data and config folder of one test, empty.
struct Folders(PathBuf);

impl Folders {
    fn new(test: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/store")
            .join(test);
        let _ = fs::remove_dir_all(&root);
        Self(root)
    }

    fn data(&self) -> PathBuf {
        self.0.join("data")
    }

    fn config(&self) -> PathBuf {
        self.0.join("config")
    }

    fn key_file(&self) -> PathBuf {
        self.config().join(KEY_FILE)
    }

    async fn open(&self) -> Result<Store, StoreError> {
        Store::open(&self.data(), &self.config()).await
    }

    /// Encrypted files below `chunks` or `pages`.
    fn files(&self, kind: &str) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for folder in fs::read_dir(self.data().join(kind)).unwrap() {
            for file in fs::read_dir(folder.unwrap().path()).unwrap() {
                files.push(file.unwrap().path());
            }
        }
        files
    }
}

fn file(path: &str, contents: &[&[u8]]) -> Entry {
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
        mode: Some(0o640),
        readonly: false,
    }
}

/// The database behind the store's back.
async fn connect(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

async fn put(store: &Store, run: i64, plain: &[u8]) -> Result<Stored, StoreError> {
    store
        .put_chunk(run, ChunkId::of(plain), plain.to_vec())
        .await
}

/// Stores one file per content and returns the snapshot.
async fn back_up(store: &Store, contents: &[&[u8]]) -> i64 {
    let run = store.start_run().await.unwrap();
    let mut entries = Vec::new();
    for (index, content) in contents.iter().enumerate() {
        put(store, run, content).await.unwrap();
        entries.push(file(&format!("/home/me/{index}.txt"), &[content]));
    }
    store.put_page(run, 0, entries).await.unwrap();
    store.finish_run(run, RunState::Succeeded, 1).await.unwrap();
    run
}

async fn read_back(store: &Store, snapshot: i64) -> Vec<Vec<u8>> {
    let mut contents = Vec::new();
    for entry in store.page(snapshot, 0).await.unwrap().unwrap() {
        let EntryKind::File { chunks, .. } = entry.kind else {
            panic!("only files were stored");
        };
        let mut content = Vec::new();
        for chunk in chunks {
            content.extend(store.chunk(chunk.id).await.unwrap());
        }
        contents.push(content);
    }
    contents
}

fn done(sweep: Sweep) -> (u64, u64) {
    match sweep {
        Sweep::Done(swept) => (swept.chunks.objects, swept.pages.objects),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_snapshot_survives_a_restart_with_contents_names_and_times() {
    let folders = Folders::new("restart");
    let store = folders.open().await.unwrap();
    let recovery_key = store.recovery_key();
    let run = store.start_run().await.unwrap();
    let ids = vec![ChunkId::of(b"one"), ChunkId::of(b"two")];
    assert_eq!(store.missing_chunks(run, ids.clone()).await.unwrap(), ids);
    for (bytes, id) in [(b"one", ids[0]), (b"two", ids[1])] {
        let stored = store.put_chunk(run, id, bytes.to_vec()).await.unwrap();
        assert_eq!(stored, Stored::New);
    }
    assert_eq!(store.missing_chunks(run, ids).await.unwrap(), []);
    let entries = vec![file("/home/me/Ä ö.txt", &[b"one", b"two"])];
    store.put_page(run, 0, entries.clone()).await.unwrap();
    assert!(matches!(
        store.page(run, 0).await,
        Err(StoreError::NoSnapshot(_))
    ));
    store.finish_run(run, RunState::Warnings, 1).await.unwrap();
    store.close().await;

    let store = folders.open().await.unwrap();
    assert_eq!(store.recovery_key(), recovery_key);
    assert_eq!(store.page(run, 0).await.unwrap(), Some(entries));
    assert_eq!(store.page(run, 1).await.unwrap(), None);
    assert_eq!(read_back(&store, run).await, [b"onetwo"]);
}

#[tokio::test]
async fn neither_names_nor_contents_are_readable_on_the_disk() {
    let folders = Folders::new("plain");
    let store = folders.open().await.unwrap();
    back_up(&store, &[b"very private content"]).await;
    store.close().await;
    let mut files = [folders.files("chunks"), folders.files("pages")].concat();
    files.push(folders.data().join(DATABASE));
    assert_eq!(files.len(), 3);
    let id = ChunkId::of(b"very private content");
    for path in files {
        let bytes = fs::read(&path).unwrap();
        for secret in [b"private".as_slice(), b"home/me", id.as_bytes()] {
            assert!(!bytes.windows(secret.len()).any(|part| part == secret));
        }
        assert!(!path.to_string_lossy().contains(&id.to_string()));
    }
}

#[tokio::test]
async fn the_sweep_deletes_only_what_no_snapshot_names() {
    let folders = Folders::new("sweep");
    let store = folders.open().await.unwrap();
    let old = back_up(&store, &[b"shared", b"old"]).await;
    let new = back_up(&store, &[b"shared", b"new"]).await;
    let failed = store.start_run().await.unwrap();
    put(&store, failed, b"lost").await.unwrap();
    let lost = vec![file("/lost", &[b"lost"])];
    store.put_page(failed, 0, lost).await.unwrap();
    assert_eq!(store.sweep().await.unwrap(), Sweep::BackupRunning);
    store.finish_run(failed, RunState::Failed, 0).await.unwrap();

    assert_eq!(done(store.sweep().await.unwrap()), (1, 1), "the failed run");
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    store.delete_snapshot(old).await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1), "the old one");
    assert!(matches!(
        store.chunk(ChunkId::of(b"old")).await,
        Err(StoreError::Object(ObjectError::Missing(_)))
    ));
    let contents = read_back(&store, new).await;
    assert_eq!(contents, [b"shared".to_vec(), b"new".to_vec()]);
    store.delete_snapshot(new).await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (2, 1));
    assert!(folders.files("chunks").is_empty());
}

#[tokio::test]
async fn with_an_unreadable_file_list_the_sweep_deletes_nothing() {
    let folders = Folders::new("sweep-damaged");
    let store = folders.open().await.unwrap();
    let damaged = back_up(&store, &[b"one"]).await;
    let page = folders.files("pages").remove(0);
    let good = fs::read(&page).unwrap();
    back_up(&store, &[b"two"]).await;
    let unused = store.start_run().await.unwrap();
    put(&store, unused, b"unused").await.unwrap();
    store
        .finish_run(unused, RunState::Cancelled, 0)
        .await
        .unwrap();

    let mut bad = good.clone();
    bad[30] ^= 1;
    for broken in [Some(bad), None] {
        match broken {
            Some(bytes) => fs::write(&page, bytes).unwrap(),
            None => fs::remove_file(&page).unwrap(),
        }
        assert!(matches!(
            store.sweep().await,
            Err(StoreError::FileList { snapshot, .. }) if snapshot == damaged
        ));
        assert_eq!(folders.files("chunks").len(), 3);
    }
    fs::write(&page, good).unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (1, 0));
}

/// `None` means the end of the list, so a gap must never look like it.
#[tokio::test]
async fn a_gap_in_the_file_list_is_an_error_and_never_its_end() {
    let folders = Folders::new("gap");
    let store = folders.open().await.unwrap();
    let run = store.start_run().await.unwrap();
    let page = |path: &str| vec![file(path, &[b"a"])];
    store.put_page(run, 0, page("/a")).await.unwrap();
    store.put_page(run, 2, page("/c")).await.unwrap();
    for pages in [0, 1, 2, 3] {
        assert!(matches!(
            store.finish_run(run, RunState::Succeeded, pages).await,
            Err(StoreError::PagesMissing(_))
        ));
    }
    store.put_page(run, 1, page("/b")).await.unwrap();
    store.finish_run(run, RunState::Succeeded, 3).await.unwrap();
    assert!(store.page(run, 2).await.unwrap().is_some());
    assert_eq!(store.page(run, 3).await.unwrap(), None);

    let database = connect(&folders.data().join(DATABASE)).await;
    sqlx::query("DELETE FROM run_pages WHERE page = 2")
        .execute(&database)
        .await
        .unwrap();
    assert!(matches!(
        store.page(run, 2).await,
        Err(StoreError::PagesMissing(_))
    ));
    assert!(matches!(
        store.sweep().await,
        Err(StoreError::PagesMissing(_))
    ));
    assert_eq!(folders.files("pages").len(), 3);
    store.delete_snapshot(run).await.unwrap();
    assert!(matches!(
        store.page(run, 0).await,
        Err(StoreError::NoSnapshot(_))
    ));
}

#[tokio::test]
async fn a_run_cut_off_by_a_crash_has_failed_and_does_not_block_the_sweep() {
    let folders = Folders::new("crash");
    let store = folders.open().await.unwrap();
    let run = store.start_run().await.unwrap();
    put(&store, run, b"half").await.unwrap();
    let page = vec![file("/a", &[b"half"])];
    store.put_page(run, 0, page).await.unwrap();
    drop(store);
    let store = folders.open().await.unwrap();
    assert!(matches!(
        put(&store, run, b"more").await,
        Err(StoreError::NotRunning(_))
    ));
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
}

/// Runs start at any moment of a sweep. Whatever a run was told is there must still be there
/// afterwards, although no snapshot named it when the sweep began.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_never_loses_a_chunk_to_a_sweep() {
    let folders = Folders::new("race");
    let store = Arc::new(folders.open().await.unwrap());
    let contents: Vec<Vec<u8>> = (0..60u8).map(|n| vec![n; 100]).collect();
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let ids: Vec<ChunkId> = contents.iter().map(|bytes| ChunkId::of(bytes)).collect();
    for round in 0..15 {
        let snapshot = back_up(&store, &contents).await;
        store.delete_snapshot(snapshot).await.unwrap();
        let sweeping = tokio::spawn({
            let store = store.clone();
            async move { store.sweep().await.unwrap() }
        });
        tokio::time::sleep(std::time::Duration::from_millis(round)).await;
        let run = store.start_run().await.unwrap();
        let missing = store.missing_chunks(run, ids.clone()).await.unwrap();
        sweeping.await.unwrap();
        for id in ids.iter().filter(|id| !missing.contains(id)) {
            store.chunk(*id).await.unwrap();
        }
        store.finish_run(run, RunState::Failed, 0).await.unwrap();
    }
}

#[tokio::test]
async fn pages_and_chunks_need_a_running_run() {
    let folders = Folders::new("states");
    let store = folders.open().await.unwrap();
    let run = store.start_run().await.unwrap();
    let page = |content: &[u8]| vec![file("/a", &[content])];
    store.put_page(run, 0, page(b"a")).await.unwrap();
    store.put_page(run, 0, page(b"a")).await.unwrap();
    assert!(matches!(
        store.put_page(run, 0, page(b"b")).await,
        Err(StoreError::PageConflict { page: 0, .. })
    ));
    assert!(matches!(
        store.put_chunk(run, ChunkId::of(b"a"), b"b".to_vec()).await,
        Err(StoreError::Object(ObjectError::Mismatch))
    ));
    assert!(matches!(
        put(&store, run, b"").await,
        Err(StoreError::EmptyChunk)
    ));
    let mut climbing = page(b"a");
    climbing[0].path = "/a/../b".into();
    assert!(matches!(
        store.put_page(run, 1, climbing).await,
        Err(StoreError::Entry(_))
    ));
    assert!(matches!(
        store.finish_run(run, RunState::Running, 0).await,
        Err(StoreError::NotAnEnd)
    ));
    assert!(matches!(
        store.delete_snapshot(run).await,
        Err(StoreError::NoSnapshot(_))
    ));
    store.finish_run(run, RunState::Succeeded, 1).await.unwrap();
    for run in [run, run + 1] {
        let refused = [
            store.put_page(run, 1, page(b"a")).await.err(),
            put(&store, run, b"a").await.err(),
            store.missing_chunks(run, vec![]).await.err(),
            store.finish_run(run, RunState::Failed, 0).await.err(),
        ];
        for error in refused {
            assert!(
                matches!(error, Some(StoreError::NotRunning(_))),
                "{error:?}"
            );
        }
    }
    store.delete_snapshot(run).await.unwrap();
    assert!(store.start_run().await.unwrap() > run, "ids are not reused");
}

#[tokio::test]
async fn a_missing_wrong_or_broken_key_stops_the_server_and_the_saved_one_opens_it() {
    let folders = Folders::new("key");
    let store = folders.open().await.unwrap();
    let snapshot = back_up(&store, &[b"one"]).await;
    let saved = store.recovery_key();
    store.close().await;
    let database = folders.data().join(DATABASE);
    let good = fs::read(&database).unwrap();
    // As after an update: a migration is due, but the key comes first.
    let pool = connect(&database).await;
    sqlx::query("DELETE FROM _sqlx_migrations")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let before = fs::read(&database).unwrap();

    fs::remove_file(folders.key_file()).unwrap();
    let error = folders.open().await.err();
    assert!(matches!(error, Some(StoreError::Key(KeyError::Missing(_)))));
    assert!(!folders.key_file().exists(), "no new key for old backups");

    let other = Folders::new("key-other");
    other.open().await.unwrap().close().await;
    fs::copy(other.key_file(), folders.key_file()).unwrap();
    let error = folders.open().await.err();
    assert!(matches!(error, Some(StoreError::Key(KeyError::Wrong(_)))));

    for broken in [&b""[..], b"HBK1-1234", b"\xff\xfe"] {
        fs::write(folders.key_file(), broken).unwrap();
        let error = folders.open().await.err();
        assert!(matches!(error, Some(StoreError::Key(KeyError::Invalid(_)))));
    }

    assert!(fs::read(&database).unwrap() == before, "database changed");
    fs::write(&database, good).unwrap();

    fs::write(folders.key_file(), saved.to_lowercase()).unwrap();
    let store = folders.open().await.unwrap();
    assert_eq!(read_back(&store, snapshot).await, [b"one"]);
}

#[tokio::test]
async fn without_its_database_the_store_does_not_start_anew() {
    let folders = Folders::new("database");
    let store = folders.open().await.unwrap();
    back_up(&store, &[b"one"]).await;
    store.close().await;
    let database = folders.data().join(DATABASE);
    fs::remove_file(&database).unwrap();
    for _ in 0..2 {
        let error = folders.open().await.err();
        assert!(matches!(error, Some(StoreError::DatabaseLost(_))));
        assert!(!database.exists());
    }
    // To SQLite an empty file is a new database.
    fs::write(&database, b"").unwrap();
    let error = folders.open().await.err();
    assert!(matches!(error, Some(StoreError::DatabaseLost(_))));
    assert!(fs::read(&database).unwrap().is_empty());
    assert_eq!(folders.files("chunks").len(), 1);
}

#[tokio::test]
async fn one_folder_has_one_server() {
    let folders = Folders::new("lock");
    let store = folders.open().await.unwrap();
    for data in [folders.data(), folders.0.join("other-data")] {
        let error = Store::open(&data, &folders.config()).await.err();
        assert!(matches!(error, Some(StoreError::InUse(_))));
    }
    store.close().await;
    folders.open().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn only_the_server_may_read_the_key_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let folders = Folders::new("key-mode");
    folders.open().await.unwrap();
    let mode = fs::metadata(folders.key_file())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}
