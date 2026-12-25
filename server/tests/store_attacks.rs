//! What a device that was taken over, or simply stands still, can do to the store and to others.

use std::collections::BTreeMap;

use hangar_backup_protocol::{
    reason, BackupKind, ChunkId, ChunkRef, EntryKind, RunState, RunStats, MIN_CHUNK_BYTES,
};
use hangar_backup_server::person::Person;
use hangar_backup_server::store::{NewRun, RunOf, Search, Store, StoreError, Sweep};

mod common;
use common::backups::*;

const HOUR: i64 = 60 * 60 * 1000;

fn now_ms() -> i64 {
    i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap()
}

/// Bytes that do not compress.
fn noise(len: usize, seed: u32) -> Vec<u8> {
    let part = |at: u32| *ChunkId::of(&[seed.to_be_bytes(), at.to_be_bytes()].concat()).as_bytes();
    (0..).flat_map(part).take(len).collect()
}

async fn set_quota(store: &Store, bytes: i64) {
    sqlx::query("UPDATE devices SET quota_bytes = ?")
        .bind(bytes)
        .execute(&store.pool())
        .await
        .unwrap();
}

async fn measure(store: &Store) {
    for of in store.unmeasured().await.unwrap() {
        store.measure_device(&of, now_ms(), || false).await.unwrap();
    }
}

/// The content of every file, by its path.
async fn whole(store: &Store, snapshot: i64) -> BTreeMap<String, Vec<u8>> {
    let mut contents = BTreeMap::new();
    let mut page = 0;
    while let Some(entries) = store.page(snapshot, page).await.unwrap() {
        for entry in entries {
            let EntryKind::File { chunks, .. } = entry.kind else {
                continue;
            };
            let mut content = Vec::new();
            for chunk in chunks {
                content.extend(store.chunk(chunk.id).await.unwrap());
            }
            contents.insert(entry.path, content);
        }
        page += 1;
    }
    contents
}

/// Somebody with one device guesses what another one has, and asks after the sweep.
#[tokio::test]
async fn a_sweep_does_not_tell_what_another_device_has() {
    let folders = Folders::new("attack-guess");
    let store = folders.open().await.unwrap();
    let victim = add_job(&store, 1).await;
    let thief = add_job(&store, 2).await;
    back_up(&store, victim, &[b"salary: 4711"]).await;
    let guesses = [&b"salary: 4711"[..], b"salary: 4712"];
    let ids: Vec<ChunkId> = guesses.iter().map(|guess| ChunkId::of(guess)).collect();
    let run = start(&store, thief).await;
    for guess in guesses {
        put(&store, run, guess).await.unwrap();
    }
    store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    store.sweep().await.unwrap();
    let again = NewRun {
        kind: BackupKind::Incremental,
        ..thief
    };
    let run = start(&store, again).await;
    let missing = store.missing_chunks(run, ids.clone()).await.unwrap();
    assert_eq!(missing, ids, "one guess was answered otherwise");
    // The one that has it is not asked for it again.
    let run = start(&store, victim).await;
    let missing = store.missing_chunks(run, ids).await.unwrap();
    assert_eq!(missing, [ChunkId::of(guesses[1])]);
}

/// What a device sent for a backup it has, or for one it may go on with, it does not send again.
#[tokio::test]
async fn a_sweep_remembers_what_a_device_still_needs() {
    let folders = Folders::new("attack-remember");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    back_up(&store, job, &[b"kept"]).await;
    let run = start(&store, job).await;
    let mut list = home();
    put(&store, run, b"listed").await.unwrap();
    list.push(file("/home/me/a", &[b"listed"]));
    store.put_page(run, 0, list).await.unwrap();
    store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    store.sweep().await.unwrap();
    let run = start(&store, job).await;
    let ids = vec![ChunkId::of(b"kept"), ChunkId::of(b"listed")];
    assert!(store.missing_chunks(run, ids).await.unwrap().is_empty());
}

/// The limit holds in the middle of a backup too, whatever the lock period says.
#[tokio::test]
async fn a_backup_ends_when_it_goes_beyond_the_limit() {
    let folders = Folders::new("attack-limit");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    set_quota(&app.store, 100_000).await;
    app.store.set_lock(Some(365)).await.unwrap();
    let run = start(&app.store, job).await;
    let mut sent = 0;
    let refused = loop {
        let plain = noise(10_000, sent);
        match put(&app.store, run, &plain).await {
            Ok(_) => sent += 1,
            Err(error) => break error,
        }
        assert!(sent < 50, "nothing ends the run");
    };
    assert!(matches!(refused, StoreError::Quota), "{refused:?}");
    // The limit and a little more.
    assert_eq!(sent, 10);
    let (state, left): (String, i64) = sqlx::query_as(
        "SELECT state, (SELECT COUNT(*) FROM run_pages WHERE run_id = runs.id) FROM runs
         WHERE id = ?",
    )
    .bind(run.run)
    .fetch_one(&app.store.pool())
    .await
    .unwrap();
    assert_eq!((state.as_str(), left), ("failed", 0));
    let why = app.store.report(run.run).await.unwrap().reason.unwrap();
    assert_eq!(why.code, reason::QUOTA_REACHED);
    // Beginning anew helps nobody as long as that lies on the disk.
    let again = app.store.start_run(job, None).await;
    assert!(matches!(again, Err(StoreError::Quota)), "{again:?}");
    // No lock keeps it, and the sweep does not wait for the next day.
    app.clean().await;
    assert!(folders.files("chunks").is_empty());
    start(&app.store, job).await;
}

/// What runs that broke off left behind counts, and nothing counts twice.
#[tokio::test]
async fn what_broken_runs_sent_counts_until_it_is_swept() {
    let folders = Folders::new("attack-broken");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    set_quota(&store, 100_000).await;
    for seed in 0..3 {
        let run = start(&store, job).await;
        for part in 0..3 {
            put(&store, run, &noise(10_000, seed * 10 + part))
                .await
                .unwrap();
        }
        store
            .finish_run(run, end(RunState::Failed, 0))
            .await
            .unwrap();
    }
    let run = start(&store, job).await;
    put(&store, run, &noise(10_000, 100)).await.unwrap();
    let refused = put(&store, run, &noise(10_000, 101)).await;
    assert!(matches!(refused, Err(StoreError::Quota)), "{refused:?}");
    done(store.sweep().await.unwrap());
    // A backup of 60 percent, measured, and one more that adds nothing.
    let parts: Vec<Vec<u8>> = (0..6).map(|part| noise(10_000, 200 + part)).collect();
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    back_up(&store, job, &parts).await;
    measure(&store).await;
    back_up(&store, job, &parts).await;
    let run = start(&store, job).await;
    for part in 0..3 {
        put(&store, run, &noise(10_000, 300 + part)).await.unwrap();
    }
}

/// A backup breaks off, the next one goes on with it and ends well: what the first sent counts with
/// the backup, and not once more until a sweep.
#[tokio::test]
async fn a_backup_that_went_on_is_not_counted_twice() {
    let folders = Folders::new("limit-resumed");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    set_quota(&store, 1_000_000).await;
    let broken = start(&store, job).await;
    let big = noise(700_000, 1);
    put(&store, broken, &big).await.unwrap();
    let list = [home(), vec![file("/home/me/a", &[&big])]].concat();
    store.put_page(broken, 0, list.clone()).await.unwrap();
    let failed = end(RunState::Failed, 0);
    store.finish_run(broken, failed).await.unwrap();
    let begun = store.start_run(job, Some(broken.run)).await.unwrap();
    assert_eq!(begun.resumes, Some(broken.run));
    let run = RunOf {
        run: begun.run_id,
        ..broken
    };
    let known = store.missing_chunks(run, vec![ChunkId::of(&big)]);
    assert!(known.await.unwrap().is_empty());
    store.put_page(run, 0, list).await.unwrap();
    let succeeded = end(RunState::Succeeded, 1);
    store.finish_run(run, succeeded).await.unwrap();
    measure(&store).await;
    let next = NewRun {
        kind: BackupKind::Incremental,
        ..job
    };
    let run = start(&store, next).await;
    put(&store, run, &noise(200_000, 2)).await.unwrap();
    // 700 000 + 200 000 are there, so the limit holds as before.
    let refused = put(&store, run, &noise(200_000, 3)).await;
    assert!(matches!(refused, Err(StoreError::Quota)), "{refused:?}");
}

/// What a broken run sent and no backup names counts on, however well the next one ends.
#[tokio::test]
async fn a_good_backup_does_not_hide_what_a_broken_one_left() {
    let folders = Folders::new("limit-hidden");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    set_quota(&store, 1_000_000).await;
    // Named by a backup already, so naming it again forgives nothing.
    let old = noise(300_000, 1);
    back_up(&store, job, &[&old]).await;
    measure(&store).await;
    let broken = start(&store, job).await;
    put(&store, broken, &noise(500_000, 2)).await.unwrap();
    let failed = end(RunState::Failed, 0);
    store.finish_run(broken, failed).await.unwrap();
    back_up(&store, job, &[&old, &noise(100_000, 3)]).await;
    measure(&store).await;
    let run = start(&store, job).await;
    let refused = put(&store, run, &noise(200_000, 4)).await;
    assert!(matches!(refused, Err(StoreError::Quota)), "{refused:?}");
}

/// What a broken run sent counts on, although a new backup names what a deleted one had brought: that
/// is not the broken one's.
#[tokio::test]
async fn a_deleted_backup_does_not_pay_for_a_broken_one() {
    for measured in [true, false] {
        let folders = Folders::new(&format!("limit-deleted-{measured}"));
        let store = folders.open().await.unwrap();
        let job = add_job(&store, 1).await;
        set_quota(&store, 10_000_000).await;
        let old = noise(300_000, 1);
        let first = back_up(&store, job, &[&old]).await;
        if measured {
            measure(&store).await;
        }
        let broken = start(&store, job).await;
        put(&store, broken, &noise(500_000, 2)).await.unwrap();
        put(&store, broken, &noise(50_000, 3)).await.unwrap();
        let failed = end(RunState::Failed, 0);
        store.finish_run(broken, failed).await.unwrap();
        // It names one of the two that the broken one sent.
        back_up(&store, job, &[&old, &noise(50_000, 3)]).await;
        store.delete_snapshot(first).await.unwrap();
        let left = async || -> i64 {
            sqlx::query_scalar("SELECT bytes FROM fresh_bytes WHERE run_id = ?")
                .bind(broken.run)
                .fetch_one(&store.pool())
                .await
                .unwrap()
        };
        let sent = left().await;
        measure(&store).await;
        let counted = sent - left().await;
        assert!((50_000..51_000).contains(&counted), "{measured}: {counted}");
        // The next one names the same again, which takes nothing off once more.
        let kept = left().await;
        back_up(&store, job, &[&old, &noise(50_000, 3)]).await;
        measure(&store).await;
        assert_eq!(left().await, kept, "{measured}");
    }
}

/// One device leaves a run open. The space of all others comes back, and it loses nothing itself.
#[tokio::test]
async fn an_open_run_keeps_only_what_it_needs() {
    let folders = Folders::new("attack-open");
    let store = folders.open().await.unwrap();
    let owner = add_job(&store, 1).await;
    let slow = add_job(&store, 2).await;
    let old = back_up(&store, owner, &[b"old"]).await;
    back_up(&store, owner, &[b"new"]).await;
    let first = back_up(&store, slow, &[b"before"]).await;

    let run = start(
        &store,
        NewRun {
            kind: BackupKind::Incremental,
            ..slow
        },
    )
    .await;
    // On a page already, only sent, and only asked for.
    put(&store, run, b"listed").await.unwrap();
    let mut list = home();
    list.push(file("/home/me/a", &[b"listed"]));
    store.put_page(run, 0, list).await.unwrap();
    put(&store, run, b"sent").await.unwrap();
    let asked = vec![ChunkId::of(b"before")];
    assert!(store.missing_chunks(run, asked).await.unwrap().is_empty());
    let read = store.earlier_files(run, first, 0).await.unwrap().0;
    assert!(!read.is_empty());

    store.delete_snapshot(old).await.unwrap();
    assert_eq!(
        done(store.sweep().await.unwrap()),
        (1, 1),
        "only the old one"
    );
    assert!(store.unswept().await.unwrap().is_empty());

    let entries = vec![
        file("/home/me/b", &[b"sent"]),
        file("/home/me/c", &[b"before"]),
    ];
    store.put_page(run, 1, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 2))
        .await
        .unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    let contents: Vec<_> = whole(&store, run.run).await.into_values().collect();
    assert_eq!(contents, [&b"listed"[..], b"sent", b"before"]);
}

/// Runs that start, send, list and end while sweeps go on without a rest: every backup is whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backups_beside_sweeps_stay_whole() {
    let folders = Folders::new("attack-beside");
    let store = std::sync::Arc::new(folders.open().await.unwrap());
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sweeping = tokio::spawn({
        let (store, stop) = (store.clone(), stop.clone());
        async move {
            let mut sweeps = 0;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                match store.sweep().await.unwrap() {
                    Sweep::Done(_) => sweeps += 1,
                    Sweep::Interrupted(_) => {}
                    other => panic!("{other:?}"),
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            sweeps
        }
    });
    let mut devices = Vec::new();
    for token in 1..=3 {
        let job = add_job(&store, token).await;
        let store = store.clone();
        devices.push(tokio::spawn(async move {
            let mut last: Option<i64> = None;
            for round in 0..15_u32 {
                let run = start(&store, job).await;
                let mut pages = 0;
                for page in 0..4_u32 {
                    // Shared by all devices, only of this round, and one that comes and goes.
                    let contents = [
                        format!("shared {page}"),
                        format!("{token} {round} {page}"),
                        format!("again {} {page}", round % 2),
                    ];
                    let mut list = if page == 0 { home() } else { Vec::new() };
                    for (at, content) in contents.iter().enumerate() {
                        let id = ChunkId::of(content.as_bytes());
                        if !store
                            .missing_chunks(run, vec![id])
                            .await
                            .unwrap()
                            .is_empty()
                        {
                            put(&store, run, content.as_bytes()).await.unwrap();
                        }
                        tokio::task::yield_now().await;
                        let path = format!("/home/me/{page}{at}");
                        list.push(file(&path, &[content.as_bytes()]));
                    }
                    store.put_page(run, page, list).await.unwrap();
                    pages += 1;
                }
                store
                    .finish_run(run, end(RunState::Succeeded, pages))
                    .await
                    .unwrap();
                assert_eq!(whole(&store, run.run).await.len(), 12);
                if let Some(last) = last.replace(run.run) {
                    store.delete_snapshot(last).await.unwrap();
                }
            }
        }));
    }
    for device in devices {
        device.await.unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(sweeping.await.unwrap() > 0, "no sweep came to its end");
    done(store.sweep().await.unwrap());
    for snapshot in sqlx::query_scalar::<_, i64>("SELECT id FROM runs WHERE has_snapshot = 1")
        .fetch_all(&store.pool())
        .await
        .unwrap()
    {
        assert_eq!(whole(&store, snapshot).await.len(), 12);
    }
    assert_eq!(folders.files("chunks").len(), 4 + 3 * 4 + 4);
}

/// A sign of life alone keeps no run open for ever, reading a huge file does.
#[tokio::test]
async fn a_run_without_data_ends_after_hours() {
    let folders = Folders::new("attack-stalled");
    let app = app(&folders).await;
    let idle = start(&app.store, add_job(&app.store, 1).await).await;
    let reads = start(&app.store, add_job(&app.store, 2).await).await;
    let begun = now_ms();
    app.tidy(begun + 5 * HOUR).await;
    // Silent for ten minutes by then; here only the data counts.
    let running =
        async |run: hangar_backup_server::store::RunOf| app.store.check_running(run).await.is_ok();
    assert!(!running(idle).await, "silent runs end as before");
    assert!(!running(reads).await);

    let idle = start(&app.store, add_job(&app.store, 3).await).await;
    let reads = start(&app.store, add_job(&app.store, 4).await).await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let between = now_ms();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    for run in [idle, reads] {
        let stats = RunStats::default();
        app.store.progress(run, &stats, false).await.unwrap();
    }
    // The next piece of its file, which the server has not.
    let asked = vec![ChunkId::of(b"a part of a huge file")];
    app.store.missing_chunks(reads, asked).await.unwrap();
    // Somebody paused the backups of this one, and it waits.
    let waits = start(&app.store, add_job(&app.store, 5).await).await;
    // This one only says so.
    let claims = start(&app.store, add_job(&app.store, 6).await).await;
    sqlx::query("UPDATE devices SET pause_since_ms = ?, paused_by = 'admin' WHERE id = ?")
        .bind(between)
        .bind(waits.device)
        .execute(&app.store.pool())
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let later = now_ms();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    for run in [waits, claims] {
        let stats = RunStats::default();
        app.store.progress(run, &stats, true).await.unwrap();
    }
    let ended = app.store.fail_stalled(between).await.unwrap();
    assert_eq!(ended, [idle]);
    assert!(running(reads).await);
    app.store.fail_stalled(later).await.unwrap();
    assert!(running(waits).await && !running(claims).await);
    let why = app.store.report(idle.run).await.unwrap().reason.unwrap();
    assert_eq!(why.code, reason::STALLED);
}

#[tokio::test]
async fn a_device_starts_only_so_many_runs_in_an_hour() {
    let folders = Folders::new("attack-runs");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let other = add_job(&store, 2).await;
    let mut started = 0;
    let refused = loop {
        match store.start_run(job, None).await {
            Ok(_) => started += 1,
            Err(error) => break error,
        }
        assert!(started < 300, "nothing stops it");
    };
    assert!(matches!(refused, StoreError::TooManyRuns), "{refused:?}");
    // One a minute, which any program at the device may start, and the retries of a bad line.
    assert!(started >= 60 + 60, "{started}");
    start(&store, other).await;
    // An hour later it may again.
    sqlx::query("UPDATE runs SET started_ms = started_ms - ?")
        .bind(HOUR)
        .execute(&store.pool())
        .await
        .unwrap();
    start(&store, job).await;
}

/// The agent cuts files into parts of a size, and only the last one may be smaller.
#[tokio::test]
async fn a_file_is_not_cut_into_crumbs() {
    let folders = Folders::new("attack-crumbs");
    let store = folders.open().await.unwrap();
    let run = start(&store, add_job(&store, 1).await).await;
    let large = noise(MIN_CHUNK_BYTES as usize, 1);
    for plain in [&large[..], b"end"] {
        put(&store, run, plain).await.unwrap();
    }
    let crumbs: Vec<[u8; 1]> = (0..17).map(|number| [number]).collect();
    let crumbs: Vec<&[u8]> = crumbs.iter().map(<[u8; 1]>::as_slice).collect();
    for plain in &crumbs {
        put(&store, run, plain).await.unwrap();
    }
    let mut list = home();
    list.push(file("/home/me/a", &crumbs));
    let refused = store.put_page(run, 0, list).await;
    assert!(matches!(refused, Err(StoreError::Crumbs)), "{refused:?}");
    let mut list = home();
    list.push(file("/home/me/a", &[&large, b"end"]));
    let whole = list.last().unwrap();
    let EntryKind::File { chunks, .. } = &whole.kind else {
        panic!("a file");
    };
    let lens: Vec<u32> = chunks.iter().map(|chunk: &ChunkRef| chunk.len).collect();
    assert_eq!(lens, [MIN_CHUNK_BYTES, 3]);
    store.put_page(run, 0, list).await.unwrap();
}

/// After weeks without a backup, two quick ones empty nothing, and the loss is told.
#[tokio::test]
async fn two_quick_backups_after_a_break_delete_nothing() {
    let folders = Folders::new("attack-break");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.retention.keep_days', 30)")
        .execute(&app.store.pool())
        .await
        .unwrap();
    let many: Vec<String> = (0..90).map(|number| format!("file {number}")).collect();
    let many: Vec<&[u8]> = many.iter().map(String::as_bytes).collect();
    for _ in 0..5 {
        back_up(&app.store, job, &many).await;
    }
    age(&app, job.job, 40).await;
    for _ in 0..2 {
        back_up(&app.store, job, &[b"x"]).await;
        app.clean().await;
    }
    assert_eq!(left(&app).await.len(), 7);
    assert_eq!(app.store.alarms().await.unwrap().len(), 1);
}

/// The rule holds alone too: with the same files no alarm stops the clearing up.
#[tokio::test]
async fn two_quick_backups_without_a_loss_delete_nothing_either() {
    let folders = Folders::new("attack-break-calm");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.retention.keep_days', 30)")
        .execute(&app.store.pool())
        .await
        .unwrap();
    for _ in 0..5 {
        back_up(&app.store, job, &[b"x"]).await;
    }
    age(&app, job.job, 40).await;
    for _ in 0..2 {
        back_up(&app.store, job, &[b"x"]).await;
        app.clean().await;
    }
    assert_eq!(left(&app).await.len(), 7);
    assert!(app.store.alarms().await.unwrap().is_empty());
}

/// Paths of 32 KiB each make a page of 60 MiB that everybody who looks into the backup reads.
#[tokio::test]
async fn a_page_is_not_filled_with_paths() {
    let folders = Folders::new("attack-paths");
    let store = folders.open().await.unwrap();
    let run = start(&store, add_job(&store, 1).await).await;
    let list = |count: usize| {
        let long = "x".repeat(30_000);
        let files = (0..count).map(|number| file(&format!("/home/me/{number:03}{long}"), &[]));
        home().into_iter().chain(files).collect::<Vec<_>>()
    };
    let refused = store.put_page(run, 0, list(140)).await;
    assert!(
        matches!(refused, Err(StoreError::PageLimits)),
        "{refused:?}"
    );
    store.put_page(run, 0, list(139)).await.unwrap();
}

/// Neither a folder nor a search names the chunks of its files: a large file has very many.
#[tokio::test]
async fn looking_into_a_backup_takes_no_lists_of_chunks_along() {
    let folders = Folders::new("attack-look");
    let store = folders.open().await.unwrap();
    let backup = back_up(&store, add_job(&store, 1).await, &[b"content"]).await;
    let folder = store.folder(Person::Admin, backup, Some("/home/me"), None, 9);
    let search = Search {
        text: "txt",
        folder: None,
        after: None,
        limit: 9,
    };
    let found = store.search(Person::Admin, backup, search).await.unwrap();
    for entries in [folder.await.unwrap().entries, found.entries] {
        let chunks = Vec::new();
        assert_eq!(entries[0].kind, EntryKind::File { size: 7, chunks });
    }
}

/// Two jobs of one device: one run stays open and counts on what the runs of the other sent, which
/// then break off. `lists`: it also names each chunk at once.
async fn carried(test: &str, lists: bool) -> (usize, u64) {
    const LIMIT: u64 = 1_000_000;
    let folders = Folders::new(test);
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let second: i64 = sqlx::query_scalar(
        "INSERT INTO jobs (device_id, settings) SELECT device_id, settings FROM jobs WHERE id = ?
         RETURNING id",
    )
    .bind(job.job)
    .fetch_one(&store.pool())
    .await
    .unwrap();
    set_quota(&store, LIMIT as i64).await;
    let keeper = NewRun { job: second, ..job };
    let keeper = start(&store, keeper).await;
    let mut kept = 0;
    for round in 0..6 {
        let run = match store.start_run(job, None).await {
            Ok(started) => RunOf {
                device: job.device,
                run: started.run_id,
            },
            Err(StoreError::Quota) => break,
            Err(error) => panic!("{error:?}"),
        };
        let content = noise(400_000, round);
        match put(&store, run, &content).await {
            Ok(_) => {}
            Err(StoreError::Quota) => break,
            Err(error) => panic!("{error:?}"),
        }
        let missing = store.missing_chunks(keeper, vec![ChunkId::of(&content)]);
        assert_eq!(missing.await.unwrap(), []);
        if lists {
            let mut list = if round == 0 { home() } else { Vec::new() };
            list.push(file(&format!("/home/me/{round}"), &[&content]));
            store.put_page(keeper, round, list).await.unwrap();
        }
        kept += 1;
        let failed = end(RunState::Failed, 0);
        store.finish_run(run, failed).await.unwrap();
        done(store.sweep().await.unwrap());
        // Nothing counts twice, however often it is swept.
        done(store.sweep().await.unwrap());
    }
    let files = folders.files("chunks");
    let sizes = files.iter().map(|file| file.metadata().unwrap().len());
    (kept, sizes.sum())
}

#[tokio::test]
async fn an_open_run_does_not_carry_more_than_the_limit() {
    for (test, lists) in [("limit-carried", false), ("limit-listed", true)] {
        let (kept, bytes) = carried(test, lists).await;
        assert_eq!(kept, 2, "{test}: 800 000 bytes fit");
        // The one that went beyond it has yet to be swept.
        assert!(bytes < 1_300_000, "{test}: {bytes}");
    }
}

#[tokio::test]
async fn tiny_chunks_count_for_the_blocks_they_take() {
    let folders = Folders::new("limit-tiny");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    set_quota(&store, 1_000_000).await;
    let run = start(&store, job).await;
    let mut sent = 0_u32;
    let refused = loop {
        match put(&store, run, &sent.to_be_bytes()).await {
            Ok(_) => sent += 1,
            Err(error) => break error,
        }
        assert!(sent < 1000, "far more than the limit in blocks");
    };
    assert!(matches!(refused, StoreError::Quota), "{refused:?}");
    assert_eq!(sent, 1_050_000 / 4096);
}

/// Its base is deleted while a run goes by it: the sweep goes on, the run may go on as well, and
/// the space comes back once it is over.
#[tokio::test]
async fn a_run_keeps_its_base_and_holds_no_sweep_up() {
    let folders = Folders::new("base-deleted");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let base = back_up(&store, job, &[b"base", b"changed"]).await;
    let unused = back_up(&store, add_job(&store, 2).await, &[b"unused"]).await;
    let incremental = NewRun {
        kind: BackupKind::Incremental,
        ..job
    };
    let run = start(&store, incremental).await;
    store.delete_snapshot(base).await.unwrap();
    store.delete_snapshot(unused).await.unwrap();
    assert_eq!(store.unswept().await.unwrap(), [unused]);
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
    assert_eq!(store.unswept().await.unwrap(), [0; 0]);

    // It reads the list only now.
    let (entries, _) = store.earlier_files(run, base, 0).await.unwrap();
    assert_eq!(entries.len(), 2);
    let list = [home(), entries[..1].to_vec()].concat();
    store.put_page(run, 0, list).await.unwrap();
    let succeeded = end(RunState::Succeeded, 1);
    store.finish_run(run, succeeded).await.unwrap();
    assert_eq!(store.unswept().await.unwrap(), [base]);
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
    assert_eq!(read_back(&store, run.run).await, [b"base"]);

    // The same when it breaks off.
    let next = start(&store, incremental).await;
    store.delete_snapshot(run.run).await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()), (0, 0));
    let failed = end(RunState::Failed, 0);
    store.finish_run(next, failed).await.unwrap();
    store.drop_gone().await.unwrap();
    assert_eq!(store.unswept().await.unwrap(), [run.run]);
    assert_eq!(done(store.sweep().await.unwrap()), (1, 1));
    assert!(folders.files("chunks").is_empty());
}
