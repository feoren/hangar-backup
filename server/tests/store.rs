//! The store as the routes will use it: a run stores chunks and pages, a snapshot reads back, the
//! sweep deletes the rest.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::agent::{FinishRun, MAX_PAGE_ENTRIES};
use hangar_backup_protocol::{
    BackupKind, ChunkId, ChunkRef, Entry, EntryKind, RunState, RunStats, Trigger, Warning,
    MAX_PATH_BYTES, MAX_WARNINGS,
};
use hangar_backup_server::store::{
    KeyError, NewRun, ObjectError, RunOf, Store, StoreError, Stored, Sweep, KEY_FILE,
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
async fn connect(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

async fn put(store: &Store, run: RunOf, plain: &[u8]) -> Result<Stored, StoreError> {
    store
        .put_chunk(run, ChunkId::of(plain), plain.to_vec())
        .await
}

/// A device with one job, straight into the database.
async fn add_job(store: &Store, token: u8) -> NewRun {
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

async fn start(store: &Store, new: NewRun) -> RunOf {
    RunOf {
        device: new.device,
        run: store.start_run(new, None).await.unwrap().run_id,
    }
}

fn end(state: RunState, pages: u32) -> FinishRun {
    FinishRun {
        state,
        pages,
        stats: RunStats::default(),
        warnings: Vec::new(),
        message: None,
    }
}

/// The folders above the files, which a list has to name.
fn home() -> Vec<Entry> {
    ["/", "/home", "/home/me"].map(folder).into()
}

/// Stores one file per content and returns the snapshot.
async fn back_up(store: &Store, job: NewRun, contents: &[&[u8]]) -> i64 {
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

async fn read_back(store: &Store, snapshot: i64) -> Vec<Vec<u8>> {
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
    let job = add_job(&store, 1).await;
    let recovery_key = store.recovery_key();
    let run = start(&store, job).await;
    let ids = vec![ChunkId::of(b"one"), ChunkId::of(b"two")];
    assert_eq!(store.missing_chunks(run, ids.clone()).await.unwrap(), ids);
    for (bytes, id) in [(b"one", ids[0]), (b"two", ids[1])] {
        let stored = store.put_chunk(run, id, bytes.to_vec()).await.unwrap();
        assert_eq!(stored, Stored::New);
    }
    assert_eq!(store.missing_chunks(run, ids).await.unwrap(), []);
    let entries = [home(), vec![file("/home/me/Ä ö.txt", &[b"one", b"two"])]].concat();
    store.put_page(run, 0, entries.clone()).await.unwrap();
    assert!(matches!(
        store.page(run.run, 0).await,
        Err(StoreError::NoSnapshot(_))
    ));
    store
        .finish_run(run, end(RunState::Warnings, 1))
        .await
        .unwrap();
    store.close().await;

    let store = folders.open().await.unwrap();
    assert_eq!(store.recovery_key(), recovery_key);
    assert_eq!(store.page(run.run, 0).await.unwrap(), Some(entries));
    assert_eq!(store.page(run.run, 1).await.unwrap(), None);
    assert_eq!(read_back(&store, run.run).await, [b"onetwo"]);
}

#[tokio::test]
async fn neither_names_nor_contents_are_readable_on_the_disk() {
    let folders = Folders::new("plain");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    back_up(&store, job, &[b"very private content"]).await;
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
    let job = add_job(&store, 1).await;
    let old = back_up(&store, job, &[b"shared", b"old"]).await;
    let new = back_up(&store, job, &[b"shared", b"new"]).await;
    let cancelled = start(&store, job).await;
    put(&store, cancelled, b"lost").await.unwrap();
    let lost = vec![folder("/"), file("/lost", &[b"lost"])];
    store.put_page(cancelled, 0, lost).await.unwrap();
    assert_eq!(store.sweep().await.unwrap(), Sweep::BackupRunning);
    store
        .finish_run(cancelled, end(RunState::Cancelled, 0))
        .await
        .unwrap();

    assert_eq!(
        done(store.sweep().await.unwrap()),
        (1, 1),
        "the cancelled run"
    );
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
    let job = add_job(&store, 1).await;
    let damaged = back_up(&store, job, &[b"one"]).await;
    let page = folders.files("pages").remove(0);
    let good = fs::read(&page).unwrap();
    back_up(&store, job, &[b"two"]).await;
    let unused = start(&store, job).await;
    put(&store, unused, b"unused").await.unwrap();
    store
        .finish_run(unused, end(RunState::Cancelled, 0))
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
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"a").await.unwrap();
    let page = |path: &str| vec![file(path, &[b"a"])];
    let first = vec![folder("/"), file("/a", &[b"a"])];
    store.put_page(run, 0, first).await.unwrap();
    assert!(matches!(
        store.put_page(run, 2, page("/c")).await,
        Err(StoreError::PagesMissing(_))
    ));
    for pages in [0, 2, 3] {
        assert!(matches!(
            store.finish_run(run, end(RunState::Succeeded, pages)).await,
            Err(StoreError::PagesMissing(_))
        ));
    }
    store.put_page(run, 1, page("/b")).await.unwrap();
    store.put_page(run, 2, page("/c")).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 3))
        .await
        .unwrap();
    assert!(store.page(run.run, 2).await.unwrap().is_some());
    assert_eq!(store.page(run.run, 3).await.unwrap(), None);

    let database = connect(&folders.data().join(DATABASE)).await;
    sqlx::query("DELETE FROM run_pages WHERE page = 2")
        .execute(&database)
        .await
        .unwrap();
    assert!(matches!(
        store.page(run.run, 2).await,
        Err(StoreError::PagesMissing(_))
    ));
    assert!(matches!(
        store.sweep().await,
        Err(StoreError::PagesMissing(_))
    ));
    assert_eq!(folders.files("pages").len(), 3);
    store.delete_snapshot(run.run).await.unwrap();
    assert!(matches!(
        store.page(run.run, 0).await,
        Err(StoreError::NoSnapshot(_))
    ));
}

#[tokio::test]
async fn a_run_cut_off_by_a_crash_has_failed_and_does_not_block_the_sweep() {
    let folders = Folders::new("crash");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"half").await.unwrap();
    let page = vec![folder("/"), file("/a", &[b"half"])];
    store.put_page(run, 0, page).await.unwrap();
    drop(store);
    let store = folders.open().await.unwrap();
    assert!(matches!(
        put(&store, run, b"more").await,
        Err(StoreError::NotRunning(_))
    ));
    // The next run may go on with it, but not for ever.
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    store.forget_broken(i64::MAX).await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
}

/// Runs start at any moment of a sweep. Whatever a run was told is there must still be there
/// afterwards, although no snapshot named it when the sweep began.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_never_loses_a_chunk_to_a_sweep() {
    let folders = Folders::new("race");
    let store = Arc::new(folders.open().await.unwrap());
    let job = add_job(&store, 1).await;
    let contents: Vec<Vec<u8>> = (0..60u8).map(|n| vec![n; 100]).collect();
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let ids: Vec<ChunkId> = contents.iter().map(|bytes| ChunkId::of(bytes)).collect();
    for round in 0..15 {
        let snapshot = back_up(&store, job, &contents).await;
        store.delete_snapshot(snapshot).await.unwrap();
        let sweeping = tokio::spawn({
            let store = store.clone();
            async move { store.sweep().await.unwrap() }
        });
        tokio::time::sleep(std::time::Duration::from_millis(round)).await;
        let run = start(&store, job).await;
        let missing = store.missing_chunks(run, ids.clone()).await.unwrap();
        sweeping.await.unwrap();
        for id in ids.iter().filter(|id| !missing.contains(id)) {
            store.chunk(*id).await.unwrap();
        }
        store
            .finish_run(run, end(RunState::Failed, 0))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn pages_and_chunks_need_a_running_run() {
    let folders = Folders::new("states");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"a").await.unwrap();
    put(&store, run, b"b").await.unwrap();
    let page = |content: &[u8]| vec![folder("/"), file("/a", &[content])];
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
    climbing[1].path = "/a/../b".into();
    assert!(matches!(
        store.put_page(run, 1, climbing).await,
        Err(StoreError::Entry(_))
    ));
    assert!(matches!(
        store.finish_run(run, end(RunState::Running, 0)).await,
        Err(StoreError::NotAnEnd)
    ));
    assert!(matches!(
        store.delete_snapshot(run.run).await,
        Err(StoreError::NoSnapshot(_))
    ));
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    let next = RunOf {
        run: run.run + 1,
        ..run
    };
    for run in [run, next] {
        let refused = [
            store.put_page(run, 1, page(b"a")).await.err(),
            put(&store, run, b"a").await.err(),
            store.missing_chunks(run, vec![]).await.err(),
            store.finish_run(run, end(RunState::Failed, 0)).await.err(),
        ];
        for error in refused {
            assert!(
                matches!(error, Some(StoreError::NotRunning(_))),
                "{error:?}"
            );
        }
    }
    store.delete_snapshot(run.run).await.unwrap();
    assert!(start(&store, job).await.run > run.run, "ids are not reused");
}

#[tokio::test]
async fn a_missing_wrong_or_broken_key_stops_the_server_and_the_saved_one_opens_it() {
    let folders = Folders::new("key");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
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
    let job = add_job(&store, 1).await;
    back_up(&store, job, &[b"one"]).await;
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

#[tokio::test]
async fn a_device_learns_nothing_about_the_chunks_of_another_one() {
    let folders = Folders::new("devices");
    let store = folders.open().await.unwrap();
    let (one, other) = (add_job(&store, 1).await, add_job(&store, 2).await);
    back_up(&store, one, &[b"known to one"]).await;
    let run = start(&store, other).await;
    let id = ChunkId::of(b"known to one");
    assert_eq!(store.missing_chunks(run, vec![id]).await.unwrap(), [id]);
    let page = || vec![folder("/"), file("/stolen", &[b"known to one"])];
    assert!(matches!(
        store.put_page(run, 0, page()).await,
        Err(StoreError::ChunksMissing)
    ));
    // Sent by itself, it is stored once all the same.
    assert_eq!(
        put(&store, run, b"known to one").await.unwrap(),
        Stored::Known
    );
    assert_eq!(store.missing_chunks(run, vec![id]).await.unwrap(), []);
    store.put_page(run, 0, page()).await.unwrap();
    assert_eq!(folders.files("chunks").len(), 1);

    let foreign = RunOf {
        device: one.device,
        run: run.run,
    };
    let refused = [
        store.put_page(foreign, 1, page()).await.err(),
        put(&store, foreign, b"x").await.err(),
        store.missing_chunks(foreign, vec![]).await.err(),
        store.progress(foreign, &RunStats::default()).await.err(),
        store
            .finish_run(foreign, end(RunState::Failed, 0))
            .await
            .err(),
        store
            .finish_run(foreign, end(RunState::Running, 0))
            .await
            .err(),
    ];
    for error in &refused[..5] {
        assert!(
            matches!(error, Some(StoreError::NotRunning(_))),
            "{error:?}"
        );
    }
    let wrong = NewRun {
        device: one.device,
        ..other
    };
    assert!(matches!(
        store.start_run(wrong, None).await,
        Err(StoreError::NoJob(_))
    ));
}

/// Otherwise every later backup would pass the damage on and still call itself a success.
#[tokio::test]
async fn a_full_run_asks_for_damaged_and_lost_chunks_again() {
    let folders = Folders::new("heal");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let first = back_up(&store, job, &[b"content"]).await;
    let path = folders.files("chunks").remove(0);
    let good = fs::read(&path).unwrap();
    let mut bad = good.clone();
    *bad.last_mut().unwrap() ^= 1;
    for broken in [Some(bad), Some(Vec::new()), None] {
        match broken {
            Some(bytes) => fs::write(&path, bytes).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        let run = start(&store, job).await;
        let id = ChunkId::of(b"content");
        assert_eq!(store.missing_chunks(run, vec![id]).await.unwrap(), [id]);
        assert_eq!(put(&store, run, b"content").await.unwrap(), Stored::New);
        assert_eq!(store.missing_chunks(run, vec![id]).await.unwrap(), []);
        assert_eq!(read_back(&store, first).await, [b"content"], "healed");
        store
            .finish_run(run, end(RunState::Cancelled, 0))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_page_names_only_chunks_that_are_there_and_keeps_the_limits() {
    let folders = Folders::new("pages");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"there").await.unwrap();
    let refused = |entries| store.put_page(run, 0, entries);
    assert!(matches!(
        refused(vec![folder("/"), file("/a", &[b"there", b"not there"])]).await,
        Err(StoreError::ChunksMissing)
    ));
    // The right chunk with a wrong length would restore another size than the list says.
    let mut longer = file("/a", &[b"there"]);
    if let EntryKind::File { size, chunks } = &mut longer.kind {
        chunks[0].len = 6;
        *size = 6;
    }
    assert!(matches!(
        refused(vec![folder("/"), longer]).await,
        Err(StoreError::ChunksMissing)
    ));
    let many = |count: usize| {
        let files = (1..count).map(|n| file(&format!("/{n:05}"), &[]));
        std::iter::once(folder("/")).chain(files).collect()
    };
    assert!(matches!(
        refused(many(MAX_PAGE_ENTRIES + 1)).await,
        Err(StoreError::PageLimits)
    ));
    store
        .put_page(run, 0, many(MAX_PAGE_ENTRIES))
        .await
        .unwrap();
    fs::remove_file(folders.files("chunks").remove(0)).unwrap();
    assert!(matches!(
        store.put_page(run, 1, vec![file("/a", &[b"there"])]).await,
        Err(StoreError::ChunksMissing)
    ));
}

#[tokio::test]
async fn a_job_runs_once_at_a_time_and_a_silent_run_fails() {
    let folders = Folders::new("silent");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    // The agent starts anew after a crash, or never heard of the first one.
    let lost = run;
    let run = start(&store, job).await;
    assert!(matches!(
        store.progress(lost, &RunStats::default()).await,
        Err(StoreError::NotRunning(_))
    ));
    let other = start(&store, add_job(&store, 2).await).await;
    assert!(!store.progress(run, &RunStats::default()).await.unwrap());
    store.cancel_run(run.run).await.unwrap();
    assert!(store.progress(run, &RunStats::default()).await.unwrap());
    assert!(!store.progress(other, &RunStats::default()).await.unwrap());

    assert_eq!(store.fail_runs(0).await.unwrap(), [0i64; 0]);
    let mut failed = store.fail_runs(i64::MAX).await.unwrap();
    failed.sort();
    assert_eq!(failed, [run.run, other.run]);
    assert!(matches!(
        store.progress(run, &RunStats::default()).await,
        Err(StoreError::NotRunning(_))
    ));
    assert!(matches!(
        store.cancel_run(run.run).await,
        Err(StoreError::NotRunning(_))
    ));
    start(&store, job).await;
}

#[tokio::test]
async fn the_end_of_a_run_can_be_repeated_and_its_report_stays_secret_and_readable() {
    let folders = Folders::new("report");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let page = [home(), vec![file("/home/me/empty", &[])]].concat();
    store.put_page(run, 0, page).await.unwrap();
    let warnings = vec![Warning {
        path: "/home/me/private.txt".into(),
        message: "not readable".into(),
    }];
    let finish = || FinishRun {
        warnings: warnings.clone(),
        message: Some("private message".into()),
        ..end(RunState::Succeeded, 1)
    };
    store.finish_run(run, finish()).await.unwrap();
    // With warnings it is no plain success, whatever the agent says.
    let state: String = sqlx::query_scalar("SELECT state FROM runs")
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(state, "warnings");
    store.finish_run(run, finish()).await.unwrap();
    assert!(matches!(
        store.finish_run(run, end(RunState::Failed, 0)).await,
        Err(StoreError::NotRunning(_))
    ));
    assert_eq!(
        done(store.sweep().await.unwrap()),
        (0, 0),
        "the report stays"
    );
    let report = store.report(run.run).await.unwrap();
    assert_eq!(report.warnings, warnings);
    assert_eq!(report.message.as_deref(), Some("private message"));
    store.close().await;
    let mut files = folders.files("pages");
    files.push(folders.data().join(DATABASE));
    for path in files {
        let bytes = fs::read(path).unwrap();
        assert!(!bytes.windows(7).any(|part| part == b"private"));
    }
}

#[tokio::test]
async fn a_full_disk_refuses_chunks_but_takes_the_end_of_the_run() {
    let folders = Folders::new("full");
    let mut store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    store.set_reserve(u64::MAX);
    assert!(matches!(
        put(&store, run, b"x").await,
        Err(StoreError::Object(ObjectError::Full(_)))
    ));
    let failed = FinishRun {
        message: Some("the disk is full".into()),
        ..end(RunState::Failed, 0)
    };
    store.finish_run(run, failed).await.unwrap();
    let report = store.report(run.run).await.unwrap();
    assert_eq!(report.message.as_deref(), Some("the disk is full"));
}

#[tokio::test]
async fn a_report_is_cut_and_a_full_disk_takes_only_its_message() {
    let folders = Folders::new("report-limits");
    let mut store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let finish = || FinishRun {
        warnings: vec![
            Warning {
                path: "ä".repeat(MAX_PATH_BYTES),
                message: "ä".repeat(5000),
            };
            MAX_WARNINGS + 1
        ],
        message: Some("x".repeat(5000)),
        ..end(RunState::Failed, 0)
    };
    let run = start(&store, job).await;
    store.finish_run(run, finish()).await.unwrap();
    let report = store.report(run.run).await.unwrap();
    assert_eq!(report.warnings.len(), MAX_WARNINGS);
    assert_eq!(report.warnings[0].path.len(), MAX_PATH_BYTES);
    assert_eq!(report.warnings[0].message.chars().count(), 1000);
    assert_eq!(report.message.unwrap().len(), 1000);

    store.set_reserve(u64::MAX);
    let run = start(&store, job).await;
    // Not the same as the first one, which is on the disk already.
    let mut other = finish();
    other.warnings[0].path = "/other".into();
    store.finish_run(run, other).await.unwrap();
    let report = store.report(run.run).await.unwrap();
    assert!(report.warnings.is_empty());
    assert_eq!(report.message.unwrap().len(), 1000);
}

#[tokio::test]
async fn skipped_files_are_never_a_plain_success() {
    let folders = Folders::new("skipped");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let mut finish = end(RunState::Succeeded, 0);
    finish.stats.files_skipped = 1;
    store.finish_run(run, finish).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM runs")
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(state, "warnings");
}

/// With the size of the file beside it, the length would name small known files.
#[tokio::test]
async fn the_database_does_not_tell_the_length_of_a_chunk() {
    let folders = Folders::new("length");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"one").await.unwrap();
    put(&store, run, b"two").await.unwrap();
    let lens: Vec<i64> = sqlx::query_scalar("SELECT masked_len FROM device_chunks")
        .fetch_all(&store.pool())
        .await
        .unwrap();
    assert_eq!(lens.len(), 2);
    assert!(lens[0] != lens[1] && !lens.contains(&3));
}

/// The same id a thousand times is one piece of work, and a busy device leaves room for others.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_busy_device_does_not_keep_the_others_waiting() {
    let folders = Folders::new("fair");
    let store = Arc::new(folders.open().await.unwrap());
    let (busy, other) = (add_job(&store, 1).await, add_job(&store, 2).await);
    let run = start(&store, busy).await;
    let mut ids = Vec::new();
    for n in 0..20u8 {
        let plain: Vec<u8> = (0..2_000_000u32)
            .map(|i| (i.wrapping_mul(i) >> 7) as u8 ^ n)
            .collect();
        ids.push(ChunkId::of(&plain));
        store
            .put_chunk(run, ids[usize::from(n)], plain)
            .await
            .unwrap();
    }
    let repeated = vec![ids[0]; 1000];
    assert_eq!(store.missing_chunks(run, repeated).await.unwrap(), []);
    let hogs: Vec<_> = (0..30)
        .map(|_| {
            let (store, ids) = (store.clone(), ids.clone());
            tokio::spawn(async move { store.missing_chunks(run, ids).await.unwrap() })
        })
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let run = start(&store, other).await;
    put(&store, run, b"small").await.unwrap();
    let waiting = hogs.iter().filter(|hog| !hog.is_finished()).count();
    assert!(
        waiting > 20,
        "the small one came after {} others",
        30 - waiting
    );
    for hog in hogs {
        hog.await.unwrap();
    }
}

fn folder(path: &str) -> Entry {
    Entry {
        kind: EntryKind::Directory,
        ..file(path, &[])
    }
}

/// Whoever restores relies on the order, and a device must not smuggle anything into a backup that
/// its job does not name.
#[tokio::test]
async fn a_file_list_is_in_order_and_stays_below_the_paths_of_its_job() {
    let folders = Folders::new("order");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    sqlx::query("UPDATE jobs SET settings = ?")
        .bind(r#"{"paths":["/home/me","c:/Users"]}"#)
        .execute(&store.pool())
        .await
        .unwrap();
    let run = start(&store, job).await;
    let refused = async |page: u32, entries: Vec<Entry>| {
        matches!(
            store.put_page(run, page, entries).await,
            Err(StoreError::Order)
        )
    };
    let a = || file("/home/me/a", &[]);
    let me = || folder("/home/me");
    assert!(refused(0, vec![me(), file("/home/me/b", &[]), a()]).await);
    assert!(refused(0, vec![me(), a(), a()]).await, "twice");
    assert!(refused(0, vec![me(), a(), file("/home/me/a/x", &[])]).await);
    assert!(refused(0, vec![a()]).await, "its folder is missing");
    let deep = || file("/home/me/sub/deep/x", &[]);
    assert!(refused(0, vec![me(), deep()]).await);
    assert!(refused(0, vec![me(), folder("/home/me/sub"), deep()]).await);
    assert!(refused(0, vec![file("/home/you", &[])]).await);
    assert!(refused(0, vec![file("/home", &[])]).await);
    let first = vec![folder("/home/me"), file("/home/me/b", &[])];
    store.put_page(run, 0, first.clone()).await.unwrap();
    // The same across two pages, also when the first one came twice.
    store.put_page(run, 0, first).await.unwrap();
    assert!(refused(1, vec![file("/home/me/b", &[])]).await);
    assert!(refused(1, vec![file("/home/me/b/x", &[])]).await);
    assert!(refused(1, vec![a()]).await);
    assert!(refused(1, vec![file("/home/me/sub/x", &[])]).await);
    // The agent writes drives in upper case.
    let sub = [folder("/home/me/c"), file("/home/me/c/x", &[])];
    let last = [file("/home/me/d", &[]), folder("C:/Users")];
    let last: Vec<_> = sub.into_iter().chain(last).collect();
    store.put_page(run, 1, last).await.unwrap();
    let succeeded = end(RunState::Succeeded, 2);
    store.finish_run(run, succeeded).await.unwrap();
}

#[tokio::test]
async fn folders_and_files_are_found_wherever_their_page_is() {
    let folders = Folders::new("browse");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    sqlx::query("UPDATE jobs SET settings = ?")
        .bind(r#"{"paths":["/a","/a b","/c"]}"#)
        .execute(&store.pool())
        .await
        .unwrap();
    let run = start(&store, job).await;
    let mut entries = vec![folder("/a"), folder("/a/deep")];
    entries.extend((0..40).map(|n| file(&format!("/a/deep/{n:02}"), &[])));
    entries.extend([file("/a/last", &[]), file("/a b", &[]), folder("/c")]);
    // Small pages, so every answer spans some and skips others.
    let mut pages = 0;
    for page in entries.chunks(3) {
        store.put_page(run, pages, page.to_vec()).await.unwrap();
        pages += 1;
    }
    let succeeded = end(RunState::Succeeded, pages);
    store.finish_run(run, succeeded).await.unwrap();

    let list = async |path: Option<&str>, after: Option<&str>, limit: usize| {
        let folder = store.folder(run.run, path, after, limit).await.unwrap();
        let names: Vec<_> = folder.entries.into_iter().map(|entry| entry.path).collect();
        (names, folder.next)
    };
    let names = |list: &[&str]| {
        list.iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        list(None, None, 9).await,
        (names(&["/a", "/a b", "/c"]), None)
    );
    let inside = (names(&["/a/deep", "/a/last"]), None);
    assert_eq!(list(Some("/a"), None, 9).await, inside);
    assert_eq!(list(Some("/c"), None, 9).await, (names(&[]), None));
    let (first, next) = list(Some("/a/deep"), None, 30).await;
    assert_eq!((first.len(), next.as_deref()), (30, Some("/a/deep/29")));
    let (rest, next) = list(Some("/a/deep"), next.as_deref(), 30).await;
    assert_eq!((rest.len(), next), (10, None));
    assert_eq!(rest[0], "/a/deep/30");

    for entry in &entries {
        assert_eq!(store.entry(run.run, &entry.path).await.unwrap(), *entry);
    }
    for missing in ["/", "/a/deep/40", "/zzz", "/a/dee"] {
        assert!(matches!(
            store.entry(run.run, missing).await,
            Err(StoreError::NotListed)
        ));
    }
    assert!(matches!(
        store.folder(run.run, Some("/a/last"), None, 9).await,
        Err(StoreError::NotListed)
    ));
}

/// As `back_up`, with a run of this kind. Tells what it was compared with.
async fn run_kind(store: &Store, job: NewRun, kind: BackupKind) -> (i64, BackupKind, Option<i64>) {
    let started = store.start_run(NewRun { kind, ..job }, None).await.unwrap();
    let run = RunOf {
        device: job.device,
        run: started.run_id,
    };
    store.put_page(run, 0, home()).await.unwrap();
    let succeeded = end(RunState::Succeeded, 1);
    store.finish_run(run, succeeded).await.unwrap();
    (started.run_id, started.kind, started.baseline)
}

#[tokio::test]
async fn each_kind_compares_with_the_right_snapshot() {
    use BackupKind::{Differential, Full, Incremental};
    let folders = Folders::new("baseline");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    // Another job's snapshots say nothing about this one.
    back_up(&store, add_job(&store, 2).await, &[b"x"]).await;
    for kind in [Incremental, Differential] {
        let other = store.start_run(NewRun { kind, ..job }, None).await.unwrap();
        assert_eq!((other.kind, other.baseline), (Full, None));
    }
    let (full, ..) = run_kind(&store, job, Full).await;
    let (first, kind, baseline) = run_kind(&store, job, Incremental).await;
    assert_eq!((kind, baseline), (Incremental, Some(full)));
    let (second, _, baseline) = run_kind(&store, job, Incremental).await;
    assert_eq!(baseline, Some(first));
    let (third, kind, baseline) = run_kind(&store, job, Differential).await;
    assert_eq!((kind, baseline), (Differential, Some(full)));
    assert_eq!(run_kind(&store, job, Full).await.2, None);
    let (_, _, baseline) = run_kind(&store, job, Differential).await;
    assert_eq!(baseline, Some(third + 1));
    // What is deleted or failed is no baseline.
    let broken = start(&store, job).await;
    store.put_page(broken, 0, home()).await.unwrap();
    let failed = end(RunState::Failed, 0);
    store.finish_run(broken, failed).await.unwrap();
    for snapshot in [third, third + 1, third + 2] {
        store.delete_snapshot(snapshot).await.unwrap();
    }
    assert_eq!(
        run_kind(&store, job, Incremental).await.2,
        Some(second),
        "the newest that is left"
    );
}

/// One lost chunk costs one file, a damaged page its files, and neither the backup.
#[tokio::test]
async fn only_files_with_all_their_chunks_are_taken_over() {
    let folders = Folders::new("earlier");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    let large = vec![7u8; 5000];
    for plain in [b"one".as_slice(), b"two", &large] {
        put(&store, run, plain).await.unwrap();
    }
    let unsettled = Entry {
        changed_ns: None,
        ..file("/home/me/d", &[b"one"])
    };
    let good = file("/home/me/a", &[b"one", b"two"]);
    let lost = file("/home/me/b", &[&large, b"one"]);
    let empty = file("/home/me/c", &[]);
    let files = vec![good.clone(), lost, empty.clone(), unsettled];
    store
        .put_page(run, 0, [home(), files].concat())
        .await
        .unwrap();
    let last = file("/home/me/e", &[b"two"]);
    store.put_page(run, 1, vec![last.clone()]).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 2))
        .await
        .unwrap();
    let chunk = folders
        .files("chunks")
        .into_iter()
        .min_by_key(|path| fs::read(path).unwrap().len())
        .unwrap();
    assert!(fs::metadata(&chunk).unwrap().len() < 4000);

    let incremental = NewRun {
        kind: BackupKind::Incremental,
        ..job
    };
    let next = start(&store, incremental).await;
    let (entries, page) = store.earlier_files(next, run.run, 0).await.unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(page, Some(1));
    // Which file holds which chunk does not show in its name, so every one goes once.
    let mut seen = Vec::new();
    for path in folders.files("chunks") {
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let (entries, _) = store.earlier_files(next, run.run, 0).await.unwrap();
        seen.push(entries.into_iter().map(|e| e.path).collect::<Vec<_>>());
        fs::write(&path, bytes).unwrap();
    }
    seen.sort();
    assert_eq!(
        seen,
        [
            vec!["/home/me/a", "/home/me/c"],
            vec!["/home/me/b", "/home/me/c"],
            vec!["/home/me/c"],
        ]
    );
    let (entries, page) = store.earlier_files(next, run.run, 1).await.unwrap();
    assert_eq!((entries, page), (vec![last], None));
    let (entries, page) = store.earlier_files(next, run.run, 2).await.unwrap();
    assert_eq!((entries.len(), page), (0, None));

    for path in folders.files("pages") {
        fs::write(&path, b"damaged").unwrap();
    }
    let (entries, page) = store.earlier_files(next, run.run, 0).await.unwrap();
    assert_eq!((entries.len(), page), (0, Some(1)), "and the next page");
    // A folder in its place cannot be read at all, as on a bad sector.
    for path in folders.files("pages") {
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
    }
    let (entries, page) = store.earlier_files(next, run.run, 0).await.unwrap();
    assert_eq!((entries.len(), page), (0, Some(1)));
    // Deleted meanwhile: nothing to build upon any more, and no error.
    store.delete_snapshot(run.run).await.unwrap();
    let (entries, page) = store.earlier_files(next, run.run, 0).await.unwrap();
    assert_eq!((entries.len(), page), (0, None));
}

#[tokio::test]
async fn a_run_reads_only_the_lists_it_builds_upon_and_only_while_it_runs() {
    let folders = Folders::new("earlier-access");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let stranger = add_job(&store, 2).await;
    let foreign = back_up(&store, stranger, &[b"secret"]).await;
    let old = back_up(&store, job, &[b"old"]).await;
    let baseline = back_up(&store, job, &[b"new"]).await;
    let incremental = NewRun {
        kind: BackupKind::Incremental,
        ..job
    };
    let run = start(&store, incremental).await;
    assert!(store.earlier_files(run, baseline, 0).await.is_ok());
    for other in [foreign, old, run.run, 99] {
        assert!(matches!(
            store.earlier_files(run, other, 0).await,
            Err(StoreError::NoSnapshot(_))
        ));
    }
    let as_stranger = RunOf {
        device: stranger.device,
        ..run
    };
    assert!(matches!(
        store.earlier_files(as_stranger, baseline, 0).await,
        Err(StoreError::NotRunning(_))
    ));
    let cancelled = end(RunState::Cancelled, 0);
    store.finish_run(run, cancelled).await.unwrap();
    assert!(matches!(
        store.earlier_files(run, baseline, 0).await,
        Err(StoreError::NotRunning(_))
    ));
}

#[tokio::test]
async fn a_run_goes_on_with_the_one_that_broke_off() {
    let folders = Folders::new("resume");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let incremental = NewRun {
        kind: BackupKind::Incremental,
        ..job
    };
    let begin = |new: NewRun, after: Option<i64>| {
        let store = &store;
        async move {
            let started = store.start_run(new, after).await.unwrap();
            let run = RunOf {
                device: new.device,
                run: started.run_id,
            };
            (run, started)
        }
    };
    // The first one gets two pages far, the second only one, the third nowhere.
    let (far, _) = begin(job, None).await;
    put(&store, far, b"one").await.unwrap();
    let one = file("/home/me/one", &[b"one"]);
    let first = [home(), vec![one.clone()]].concat();
    store.put_page(far, 0, first.clone()).await.unwrap();
    let two = file("/home/me/two", &[b"one"]);
    store.put_page(far, 1, vec![two.clone()]).await.unwrap();
    let (near, started) = begin(job, Some(far.run)).await;
    assert_eq!(started.resumes, Some(far.run));
    store.put_page(near, 0, first).await.unwrap();
    let failed = end(RunState::Failed, 0);
    store.finish_run(near, failed).await.unwrap();
    begin(job, Some(near.run)).await;
    assert_eq!(store.fail_runs(i64::MAX).await.unwrap().len(), 1);
    assert_eq!(
        done(store.sweep().await.unwrap()),
        (0, 0),
        "all still there"
    );

    let (run, started) = begin(job, Some(near.run + 1)).await;
    assert_eq!(started.resumes, Some(far.run), "the one that got furthest");
    let (entries, next) = store.earlier_files(run, far.run, 0).await.unwrap();
    assert_eq!((entries, next), (vec![one], Some(1)));
    let (entries, next) = store.earlier_files(run, far.run, 1).await.unwrap();
    assert_eq!((entries, next), (vec![two], None));
    let page = [home(), vec![file("/home/me/one", &[b"one"])]].concat();
    store.put_page(run, 0, page).await.unwrap();
    let succeeded = end(RunState::Succeeded, 1);
    store.finish_run(run, succeeded).await.unwrap();
    // Now there is a snapshot to build upon, and the pieces go.
    let (run, started) = begin(incremental, None).await;
    assert_eq!(started.resumes, None);

    // A full run reads every file, so it does not go on with what another kind took over.
    store.put_page(run, 0, home()).await.unwrap();
    store.fail_runs(i64::MAX).await.unwrap();
    let (full, started) = begin(job, Some(run.run)).await;
    assert_eq!(started.resumes, None);
    // Nor with that of an earlier order: somebody wants it all read again.
    store.put_page(full, 0, home()).await.unwrap();
    store.fail_runs(i64::MAX).await.unwrap();
    assert_eq!(begin(job, None).await.1.resumes, None);
    let again = begin(job, Some(full.run)).await.1;
    assert_eq!(again.resumes, Some(full.run));
    assert_eq!(begin(incremental, None).await.1.resumes, Some(run.run));
}

#[tokio::test]
async fn nobody_goes_on_with_a_cancelled_run() {
    let folders = Folders::new("resume-cancelled");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    store.put_page(run, 0, home()).await.unwrap();
    store.cancel_run(run.run).await.unwrap();
    // The line breaks before the device hears of it.
    store.fail_runs(i64::MAX).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM runs")
        .fetch_one(&store.pool())
        .await
        .unwrap();
    assert_eq!(state, "cancelled");
    assert!(matches!(
        store.start_run(job, Some(run.run)).await,
        Err(StoreError::Cancelled)
    ));
    let next = store.start_run(job, None).await.unwrap();
    assert_eq!(next.resumes, None, "a new order starts anew");

    // The device says itself that it failed, before it hears of the cancel.
    let incremental = NewRun {
        kind: BackupKind::Incremental,
        ..job
    };
    back_up(&store, job, &[b"x"]).await;
    let run = start(&store, incremental).await;
    store.put_page(run, 0, home()).await.unwrap();
    store.cancel_run(run.run).await.unwrap();
    let failed = || end(RunState::Failed, 0);
    store.finish_run(run, failed()).await.unwrap();
    store.finish_run(run, failed()).await.unwrap();
    let next = store.start_run(incremental, None).await.unwrap();
    assert_eq!(next.resumes, None);

    // The answer to the second try got lost, and the admin ended that one.
    store.fail_runs(i64::MAX).await.unwrap();
    let lost = store.start_run(incremental, Some(next.run_id)).await;
    store.cancel_run(lost.unwrap().run_id).await.unwrap();
    assert!(matches!(
        store.start_run(incremental, Some(next.run_id)).await,
        Err(StoreError::Cancelled)
    ));
    assert_eq!(store.fail_runs(i64::MAX).await.unwrap(), [0i64; 0], "over");

    // The same, and the line was away until that one had ended for its silence.
    let first = store.start_run(incremental, None).await.unwrap().run_id;
    store.fail_runs(i64::MAX).await.unwrap();
    let lost = store.start_run(incremental, Some(first)).await.unwrap();
    store.cancel_run(lost.run_id).await.unwrap();
    store.fail_runs(i64::MAX).await.unwrap();
    assert!(matches!(
        store.start_run(incremental, Some(first)).await,
        Err(StoreError::Cancelled)
    ));
}

#[tokio::test]
async fn a_first_backup_goes_on_in_a_later_order_unless_a_full_one_is_wanted() {
    let folders = Folders::new("first-goes-on");
    let store = folders.open().await.unwrap();
    let full = add_job(&store, 1).await;
    let incremental = NewRun {
        kind: BackupKind::Incremental,
        ..full
    };
    let run = start(&store, incremental).await;
    store.put_page(run, 0, home()).await.unwrap();
    store.fail_runs(i64::MAX).await.unwrap();
    let next = store.start_run(full, None).await.unwrap();
    assert_eq!(next.resumes, None);
    store.fail_runs(i64::MAX).await.unwrap();
    let next = store.start_run(incremental, None).await.unwrap();
    assert_eq!((next.kind, next.resumes), (BackupKind::Full, Some(run.run)));
}

#[tokio::test]
async fn a_damaged_list_of_a_run_that_broke_off_does_not_stop_the_sweep() {
    let folders = Folders::new("resume-damaged");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    put(&store, run, b"one").await.unwrap();
    let page = [home(), vec![file("/home/me/one", &[b"one"])]].concat();
    store.put_page(run, 0, page).await.unwrap();
    store.fail_runs(i64::MAX).await.unwrap();
    fs::write(folders.files("pages").remove(0), b"damaged").unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (1, 0));
    let (next, started) = {
        let started = store.start_run(job, Some(run.run)).await.unwrap();
        let run = started.run_id;
        (
            RunOf {
                device: job.device,
                run,
            },
            started,
        )
    };
    assert_eq!(started.resumes, Some(run.run));
    let (entries, _) = store.earlier_files(next, run.run, 0).await.unwrap();
    assert_eq!(entries, []);
}
