//! Backups of files and images, deletions, rules, a lock period, crashes and sweeps in any order:
//! every backup that was told to be good comes back whole. `HANGAR_RANDOM_ROUNDS` makes it longer,
//! `HANGAR_RANDOM_SEED` begins with other dice.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hangar_backup_protocol::image::{Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES};
use hangar_backup_protocol::{BackupKind, ChunkId, Entry, EntryKind, RunState};
use hangar_backup_server::store::{
    NewRun, ObjectKind, ObjectName, RunOf, Store, StoreError, Sweep,
};

mod common;
use common::backups::*;

/// The content of every file, by its path.
type Contents = BTreeMap<String, Vec<u8>>;

struct Dice(u64);

impl Dice {
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (value ^ (value >> 31)) % end
    }

    fn one_in(&mut self, end: u64) -> bool {
        self.below(end) == 0
    }

    async fn wait(&mut self) {
        match self.below(4) {
            0 => tokio::time::sleep(Duration::from_millis(self.below(12))).await,
            1 => tokio::task::yield_now().await,
            _ => {}
        }
    }
}

#[derive(Default)]
struct World {
    /// What each backup must hold.
    good: Mutex<HashMap<i64, Contents>>,
    /// Backups somebody deleted: a run upon one may fail.
    deleted: Mutex<HashSet<i64>>,
    stop: AtomicBool,
    /// Now nobody starts, which would stop a sweep: only then one gets through beside the runs.
    no_starts: AtomicBool,
    /// The one that backs up a disk.
    image_job: AtomicI64,
    counts: Mutex<BTreeMap<String, u64>>,
    steps: AtomicU64,
}

impl World {
    fn count(&self, what: &str) {
        self.steps.fetch_add(1, Ordering::Relaxed);
        *self.counts.lock().unwrap().entry(what.into()).or_default() += 1;
    }

    fn over(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// Few enough that devices share many, and that one comes back after it was deleted.
fn content(dice: &mut Dice, device: i64) -> Vec<u8> {
    match dice.below(3) {
        0 => format!("shared by all {}", dice.below(25)),
        1 => format!("of device {device}: {}", dice.below(25)),
        _ => format!("fresh {device} {}", dice.below(u64::MAX)),
    }
    .into_bytes()
}

/// The parts of a disk one after the other. Its many bytes are told by their hash.
const DISK: &str = "disk";

async fn whole(store: &Store, snapshot: i64) -> Result<Contents, StoreError> {
    let mut contents = Contents::new();
    let mut page = 0;
    match store.image_page(snapshot, 0).await {
        Ok(Some(image)) => {
            let mut disk = Vec::new();
            for block in image.blocks {
                match block {
                    Block::Chunk(id) => disk.extend(store.chunk(id).await?),
                    other => panic!("{other:?}"),
                }
            }
            contents.insert(DISK.into(), ChunkId::of(&disk).as_bytes().to_vec());
            return Ok(contents);
        }
        Err(StoreError::WrongList) => {}
        other => drop(other?),
    }
    while let Some(entries) = store.page(snapshot, page).await? {
        for entry in entries {
            let EntryKind::File { chunks, .. } = entry.kind else {
                continue;
            };
            let mut content = Vec::new();
            for chunk in chunks {
                content.extend(store.chunk(chunk.id).await?);
            }
            contents.insert(entry.path, content);
        }
        page += 1;
    }
    Ok(contents)
}

/// One backup of a disk of a few blocks, on one page.
async fn one_image(
    store: &Store,
    world: &World,
    dice: &mut Dice,
    job: NewRun,
) -> Result<(), StoreError> {
    let started = store.start_run(job, None).await?;
    world.count("start of an image");
    let of = RunOf {
        device: job.device,
        run: started.run_id,
    };
    dice.wait().await;
    let mut parts: Vec<Vec<u8>> = Vec::new();
    for _ in 0..dice.below(3) {
        parts.push(vec![1 + dice.below(4) as u8; IMAGE_BLOCK_BYTES as usize]);
    }
    parts.push(content(dice, job.device));
    let ids: Vec<ChunkId> = parts.iter().map(|part| ChunkId::of(part)).collect();
    PLAIN
        .lock()
        .unwrap()
        .entry(job.job)
        .or_default()
        .extend(ids.iter().copied().zip(parts.iter().cloned()));
    for id in store.missing_chunks(of, ids.clone()).await? {
        dice.wait().await;
        let at = ids.iter().position(|other| *other == id).unwrap();
        store.put_chunk(of, id, parts[at].clone()).await?;
    }
    let broke_off = dice.one_in(3);
    if !broke_off || dice.one_in(2) {
        let page = ImagePage {
            page: 0,
            parts: vec![ImagePart {
                len: parts.iter().map(|part| part.len() as u64).sum(),
                sector: None,
            }],
            first: 0,
            blocks: ids.into_iter().map(Block::Chunk).collect(),
        };
        dice.wait().await;
        store.put_image_page(of, page).await?;
        dice.wait().await;
    }
    if broke_off {
        store.finish_run(of, end(RunState::Failed, 0)).await?;
        world.count("image broke off");
        return Ok(());
    }
    store.finish_run(of, end(RunState::Succeeded, 1)).await?;
    world.count("good image");
    let disk = ChunkId::of(&parts.concat()).as_bytes().to_vec();
    let contents = Contents::from([(DISK.into(), disk)]);
    assert_eq!(whole(store, of.run).await.unwrap(), contents, "at once");
    world.good.lock().unwrap().insert(of.run, contents);
    Ok(())
}

/// One backup, which may end in any way. `known` is what the device remembers of its contents.
async fn one_run(
    store: &Store,
    world: &World,
    dice: &mut Dice,
    job: NewRun,
    plain: &mut HashMap<ChunkId, Vec<u8>>,
    after: &mut Option<i64>,
) -> Result<(), StoreError> {
    let kind = match dice.below(5) {
        0 => BackupKind::Full,
        1 => BackupKind::Differential,
        _ => BackupKind::Incremental,
    };
    while world.no_starts.load(Ordering::SeqCst) && !world.over() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let started = store
        .start_run(NewRun { kind, ..job }, after.take())
        .await?;
    world.count("start");
    let of = RunOf {
        device: job.device,
        run: started.run_id,
    };
    *after = Some(of.run);
    dice.wait().await;
    // What earlier runs listed is taken over unread and never asked for.
    let mut earlier: BTreeMap<String, Entry> = BTreeMap::new();
    for run in [started.baseline, started.resumes].into_iter().flatten() {
        let mut next = Some(0);
        while let Some(page) = next {
            let (entries, more) = store.earlier_files(of, run, page).await?;
            world.count("earlier");
            earlier.extend(entries.into_iter().map(|entry| (entry.path.clone(), entry)));
            next = more;
            dice.wait().await;
        }
    }
    // A run may stop anywhere.
    let ends_at = dice.one_in(3).then(|| dice.below(12));
    let mut contents = Contents::new();
    let mut pages = 0;
    let count = 1 + dice.below(12);
    for page in 0..count {
        if ends_at == Some(page) {
            break;
        }
        let mut list = if page == 0 { home() } else { Vec::new() };
        for at in 0..1 + dice.below(4) {
            let path = format!("/home/me/{page:02}{at}");
            if let Some(entry) = earlier.get(&path).filter(|_| !dice.one_in(4)) {
                let EntryKind::File { chunks, .. } = &entry.kind else {
                    panic!("only files are taken over");
                };
                let content = chunks.iter().flat_map(|chunk| plain[&chunk.id].clone());
                contents.insert(path, content.collect());
                list.push(entry.clone());
                continue;
            }
            let parts: Vec<Vec<u8>> = (0..1 + dice.below(3))
                .map(|_| content(dice, job.device))
                .collect();
            let ids: Vec<ChunkId> = parts.iter().map(|part| ChunkId::of(part)).collect();
            plain.extend(ids.iter().copied().zip(parts.iter().cloned()));
            // At once, for a run that is cut off by a crash.
            PLAIN
                .lock()
                .unwrap()
                .entry(job.job)
                .or_default()
                .extend(ids.iter().copied().zip(parts.iter().cloned()));
            let missing = match dice.one_in(6) {
                true => ids.clone(),
                false => store.missing_chunks(of, ids.clone()).await?,
            };
            world.count("missing");
            dice.wait().await;
            for id in missing {
                store.put_chunk(of, id, plain[&id].clone()).await?;
                world.count("chunk");
            }
            dice.wait().await;
            let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
            contents.insert(path.clone(), parts.concat());
            // Read, but gone before it was listed.
            if dice.one_in(12) {
                contents.remove(&path);
                continue;
            }
            list.push(file(&path, &parts));
        }
        dice.wait().await;
        if list.is_empty() {
            list.push(folder(&format!("/home/me/{page:02}x")));
        }
        store.put_page(of, page as u32, list).await?;
        world.count("page");
        pages += 1;
        dice.wait().await;
    }
    if ends_at.is_some() {
        match dice.below(4) {
            // The server learns of it with the next start only.
            0 => {}
            1 => {
                store.cancel_run(of.run).await?;
                store.finish_run(of, end(RunState::Cancelled, 0)).await?;
            }
            _ => store.finish_run(of, end(RunState::Failed, 0)).await?,
        }
        world.count("broke off");
        return Ok(());
    }
    store
        .finish_run(of, end(RunState::Succeeded, pages))
        .await?;
    world.count("good");
    *after = None;
    assert_eq!(whole(store, of.run).await.unwrap(), contents, "at once");
    world.good.lock().unwrap().insert(of.run, contents);
    Ok(())
}

async fn device(store: Arc<Store>, world: Arc<World>, job: NewRun, seed: u64) {
    let mut dice = Dice(seed);
    // The ids only name what this device has read itself.
    let mut plain = HashMap::new();
    for number in 0..25 {
        for text in [
            format!("shared by all {number}"),
            format!("of device {}: {number}", job.device),
        ] {
            plain.insert(ChunkId::of(text.as_bytes()), text.into_bytes());
        }
    }
    // What it read before a crash.
    let known = PLAIN.lock().unwrap().get(&job.job).cloned();
    plain.extend(known.unwrap_or_default());
    let mut after = None;
    while !world.over() {
        let ended = match world.image_job.load(Ordering::SeqCst) == job.job {
            true => one_image(&store, &world, &mut dice, job).await,
            false => one_run(&store, &world, &mut dice, job, &mut plain, &mut after).await,
        };
        match ended {
            Ok(()) => {}
            Err(StoreError::TooManyRuns) => {
                sqlx::query(
                    "UPDATE runs SET started_ms = started_ms - 3600000 WHERE device_id = ?",
                )
                .bind(job.device)
                .execute(&store.pool())
                .await
                .unwrap();
            }
            Err(error) => {
                let what = match error {
                    StoreError::Quota => "ended: quota",
                    StoreError::NotRunning(_) => "ended: given up",
                    StoreError::Cancelled => "ended: cancelled",
                    StoreError::NoSnapshot(_) => "ended: base deleted",
                    StoreError::ChunksMissing => "ended: chunks missing",
                    other => panic!("{other:?}"),
                };
                world.count(what);
            }
        }
        dice.wait().await;
    }
}

/// By job: what its device could read again after a restart.
static PLAIN: Mutex<BTreeMap<i64, HashMap<ChunkId, Vec<u8>>>> = Mutex::new(BTreeMap::new());

async fn sweeps(store: Arc<Store>, world: Arc<World>, seed: u64) {
    let mut dice = Dice(seed);
    while !world.over() {
        world.no_starts.store(!dice.one_in(5), Ordering::SeqCst);
        let held = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE state = 'running')",
        )
        .fetch_one(&store.pool())
        .await
        .unwrap();
        match store.sweep().await {
            Ok(Sweep::Done(swept)) => {
                world.count("sweep");
                if swept.chunks.objects > 0 {
                    world.count("sweep that deleted chunks");
                    if held {
                        world.count("sweep that deleted chunks beside a run");
                    }
                }
            }
            Ok(Sweep::Interrupted(_)) => world.count("sweep interrupted"),
            Ok(Sweep::CopyRunning) => world.count("sweep waits for the copy"),
            Err(error) => panic!("the sweep: {error:?}"),
        }
        world.no_starts.store(false, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(dice.below(12))).await;
    }
}

async fn admin(store: Arc<Store>, world: Arc<World>, seed: u64) {
    let mut dice = Dice(seed);
    let mut token = 100_u8;
    while !world.over() {
        tokio::time::sleep(Duration::from_millis(dice.below(40))).await;
        match dice.below(30) {
            0 => {
                world.count("second copy");
                let _names = store.all_names().await;
                tokio::time::sleep(Duration::from_millis(dice.below(20))).await;
            }
            1 => {
                world.count("limit");
                let limit = [None, Some(100_000_i64)][dice.below(2) as usize];
                sqlx::query("UPDATE devices SET quota_bytes = ?, used_of = NULL WHERE id = 1")
                    .bind(limit)
                    .execute(&store.pool())
                    .await
                    .unwrap();
            }
            2 => {
                world.count("stalled");
                store.fail_stalled(i64::MAX).await.unwrap();
            }
            3 => {
                world.count("silent");
                store.fail_runs(i64::MAX).await.unwrap();
            }
            4 => {
                world.count("forget broken");
                store.forget_broken(i64::MAX).await.unwrap();
            }
            5 | 6 => {
                world.count("device removed");
                token = token.wrapping_add(1).max(100);
                let first = FIRST_DEVICES.lock().unwrap().pop();
                let going = match first {
                    Some(device) => device,
                    None => {
                        let Ok(id) = sqlx::query_scalar::<_, i64>(
                            "INSERT INTO devices (name, platform, os_version, agent_version,
                               token_hash, enrolled_ms) VALUES ('t', 'linux', '1', '1', ?, 0)
                             RETURNING id",
                        )
                        .bind(vec![dice.below(256) as u8; 32])
                        .fetch_one(&store.pool())
                        .await
                        else {
                            continue;
                        };
                        id
                    }
                };
                // As `Devices::remove` does it.
                sqlx::query("DELETE FROM devices WHERE id = ?")
                    .bind(going)
                    .execute(&store.pool())
                    .await
                    .unwrap();
            }
            _ => {
                let mut ids: Vec<i64> = world.good.lock().unwrap().keys().copied().collect();
                ids.sort_unstable();
                // Mostly the newest, which runs build upon; about ten stay.
                if ids.len() < 10 {
                    continue;
                }
                let at = match dice.one_in(2) {
                    true => ids.len() - 1 - dice.below(3) as usize,
                    false => dice.below(ids.len() as u64) as usize,
                };
                world.good.lock().unwrap().remove(&ids[at]);
                world.deleted.lock().unwrap().insert(ids[at]);
                store.delete_snapshot(ids[at]).await.unwrap();
                world.count("deleted");
            }
        }
    }
}

/// Devices with a low number and a backup, which are removed while sweeps go on.
static FIRST_DEVICES: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// Every backup there is can be read, and those told to be good hold what they should.
async fn check(store: &Store, world: &World, when: &str) {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1")
        .fetch_all(&store.pool())
        .await
        .unwrap();
    let mut lost = Vec::new();
    for id in &ids {
        let expected = world.good.lock().unwrap().get(id).cloned();
        match (whole(store, *id).await, expected) {
            (Ok(found), Some(expected)) => assert_eq!(found, expected, "{when}: backup {id}"),
            (Ok(_), None) => {}
            (Err(error), expected) => {
                lost.push(format!(
                    "{id} (told to be good: {}): {error}",
                    expected.is_some()
                ));
            }
        }
        world.count("read back");
    }
    assert!(
        lost.is_empty(),
        "{when}: {} of {}: {lost:#?}",
        lost.len(),
        ids.len()
    );
    for id in world.good.lock().unwrap().keys() {
        assert!(ids.contains(id), "{when}: backup {id} is not in the list");
    }
}

/// Damages some chunks. A device that has them sends them again, beside a sweep, and all is well.
async fn damage_and_heal(
    store: &Arc<Store>,
    world: &World,
    folders: &Folders,
    dice: &mut Dice,
    job: NewRun,
) {
    let files = folders.files("chunks");
    if files.is_empty() {
        return;
    }
    for _ in 0..3 {
        let path = &files[dice.below(files.len() as u64) as usize];
        std::fs::write(path, [7; 90]).unwrap();
        if dice.one_in(2) {
            let name = ObjectName::parse(path.file_name().unwrap().to_str().unwrap()).unwrap();
            store.note_damage(ObjectKind::Chunk, name).await.unwrap();
        }
    }
    let all: HashMap<ChunkId, Vec<u8>> = PLAIN
        .lock()
        .unwrap()
        .values()
        .flat_map(Clone::clone)
        .collect();
    let all: Vec<(ChunkId, Vec<u8>)> = all.into_iter().collect();
    let of = start(store, job).await;
    let mut healed = 0;
    let sweep = tokio::spawn({
        let store = store.clone();
        async move { store.sweep().await.unwrap() }
    });
    for some in all.chunks(500) {
        for (id, plain) in some {
            // Damaged is what is there but does not open.
            if matches!(store.chunk(*id).await, Err(error) if error.to_string().contains("damaged"))
            {
                store.missing_chunks(of, vec![*id]).await.unwrap();
                store.put_chunk(of, *id, plain.clone()).await.unwrap();
                healed += 1;
            }
        }
    }
    sweep.await.unwrap();
    store
        .finish_run(of, end(RunState::Failed, 0))
        .await
        .unwrap();
    (0..healed).for_each(|_| world.count("healed"));
}

/// A job that backs up a disk.
async fn add_disk(store: &Store, world: &World, token: u8) -> NewRun {
    let job = add_job(store, token).await;
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.image', json(?)) WHERE id = ?")
        .bind(r#"{"source":"/dev/sdb","disk":null}"#)
        .bind(job.job)
        .execute(&store.pool())
        .await
        .unwrap();
    world.image_job.store(job.job, Ordering::SeqCst);
    NewRun {
        kind: BackupKind::Full,
        ..job
    }
}

async fn sql(store: &Store, statement: &'static str) {
    sqlx::query(statement).execute(&store.pool()).await.unwrap();
}

/// As if the period had never been: lowering it takes days.
async fn unlock(store: &Store) {
    sql(
        store,
        "UPDATE lock_state SET days = NULL, lowering_days = NULL, lowering_from_ms = NULL",
    )
    .await;
}

async fn there(store: &Store) -> HashSet<i64> {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1")
        .fetch_all(&store.pool())
        .await
        .unwrap();
    ids.into_iter().collect()
}

/// A lock period lets nothing go. Without it a rule lets the old backups of one job go, beside a
/// sweep, and never its newest.
async fn rules(store: &Store, world: &World, job: i64) {
    store.compare_new().await.unwrap();
    store.resume_retention().await.unwrap();
    sql(
        store,
        "UPDATE alarms SET dismissed_ms = 1 WHERE dismissed_ms IS NULL",
    )
    .await;
    sqlx::query("UPDATE runs SET started_ms = started_ms - 1728000000 WHERE job_id = ?")
        .bind(job)
        .execute(&store.pool())
        .await
        .unwrap();
    let rule = "UPDATE jobs SET settings = json_set(settings, '$.retention.keep_last', ?)
                WHERE id = ?";
    let keep = |count: Option<i64>| sqlx::query(rule).bind(count).bind(job);
    keep(Some(1)).execute(&store.pool()).await.unwrap();
    let now = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();

    store.set_lock(Some(1)).await.unwrap();
    let before = there(store).await;
    store.retain(now).await.unwrap();
    for id in &before {
        let refused = store.delete_snapshot(*id).await;
        assert!(
            matches!(refused, Err(StoreError::Locked { .. })),
            "{refused:?}"
        );
        world.count("locked");
    }
    store.sweep().await.unwrap();
    assert_eq!(there(store).await, before, "locked");
    unlock(store).await;

    let own: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1 AND job_id = ? ORDER BY id")
            .bind(job)
            .fetch_all(&store.pool())
            .await
            .unwrap();
    let (retained, swept) = tokio::join!(store.retain(now), store.sweep());
    retained.unwrap();
    swept.unwrap();
    let after = there(store).await;
    for id in before.difference(&after) {
        assert!(own.contains(id), "{id} is of another job");
        world.good.lock().unwrap().remove(id);
        world.count("let go by a rule");
    }
    assert!(own.last().is_none_or(|newest| after.contains(newest)));
    keep(None).execute(&store.pool()).await.unwrap();
}

async fn reopen(folders: &Folders) -> Store {
    for _ in 0..200 {
        match folders.open().await {
            Ok(store) => return store,
            // The thread of a sweep that was cut off still deletes.
            Err(StoreError::InUse(_)) => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(error) => panic!("{error:?}"),
        }
    }
    panic!("the folders stay locked");
}

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |text| text.parse().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn whatever_happens_beside_a_sweep_a_good_backup_stays_whole() {
    let rounds = number("HANGAR_RANDOM_ROUNDS", 6);
    let seed = number("HANGAR_RANDOM_SEED", 1);
    println!("seed {seed}, {rounds} rounds");
    let mut dice = Dice(seed);
    let folders = Folders::new("random");
    let world = Arc::new(World::default());
    let mut store = Arc::new(folders.open().await.unwrap());
    // Device 1 has a limit now and then; some with low numbers are removed on the way.
    let mut jobs = vec![add_job(&store, 1).await];
    if number("HANGAR_RANDOM_REMOVE", 1) == 1 {
        for token in 50..58 {
            let job = add_job(&store, token).await;
            let content = format!("removed {token}").into_bytes();
            back_up(&store, job, &[&content]).await;
            let known = HashMap::from([(ChunkId::of(&content), content)]);
            PLAIN.lock().unwrap().insert(job.job, known);
            FIRST_DEVICES.lock().unwrap().push(job.device);
        }
    }
    for token in 2..=4 {
        jobs.push(add_job(&store, token).await);
    }
    // A second job of the same device.
    let second: i64 = sqlx::query_scalar(
        "INSERT INTO jobs (device_id, settings) SELECT device_id, settings FROM jobs WHERE id = ?
         RETURNING id",
    )
    .bind(jobs[1].job)
    .fetch_one(&store.pool())
    .await
    .unwrap();
    jobs.push(NewRun {
        job: second,
        ..jobs[1]
    });
    jobs.push(add_disk(&store, &world, 5).await);
    // The devices that were 50 to 57 go, and 60 on come later.
    let mut token = 60;
    let begun = Instant::now();
    for round in 0..rounds {
        world.stop.store(false, Ordering::SeqCst);
        let mut tasks = Vec::new();
        for job in &jobs {
            let seed = dice.below(u64::MAX);
            tasks.push(tokio::spawn(device(
                store.clone(),
                world.clone(),
                *job,
                seed,
            )));
        }
        tasks.push(tokio::spawn(sweeps(
            store.clone(),
            world.clone(),
            dice.below(u64::MAX),
        )));
        tasks.push(tokio::spawn(admin(
            store.clone(),
            world.clone(),
            dice.below(u64::MAX),
        )));
        tokio::time::sleep(Duration::from_millis(1500 + dice.below(1500))).await;
        let crash = round % 3 == 1;
        world.stop.store(!crash, Ordering::SeqCst);
        for task in tasks {
            if crash {
                task.abort();
            }
            match task.await {
                Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                _ => {}
            }
        }
        if crash {
            world.count("crash");
            // One that was being deleted is no longer expected, one that was ending may be there.
            store = Arc::new({
                drop(store);
                reopen(&folders).await
            });
        }
        check(&store, &world, "after a round").await;
        sqlx::query("UPDATE runs SET started_ms = started_ms - 3600000")
            .execute(&store.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE devices SET quota_bytes = NULL")
            .execute(&store.pool())
            .await
            .unwrap();
        damage_and_heal(&store, &world, &folders, &mut dice, jobs[1]).await;
        store.sweep().await.unwrap();
        check(&store, &world, "after the damage").await;
        let job = jobs[dice.below(jobs.len() as u64) as usize].job;
        rules(&store, &world, job).await;
        store.sweep().await.unwrap();
        check(&store, &world, "after the rules").await;
        if round % 5 == 4 {
            let Some(old) = Arc::into_inner(store) else {
                panic!("somebody has the store")
            };
            old.close().await;
            for end in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(folders.data().join(format!("{DATABASE}{end}")));
            }
            let rebuilt = Store::rebuild(&folders.data(), &folders.config())
                .await
                .unwrap();
            assert!(
                rebuilt.lost.is_empty() && rebuilt.damaged.is_empty(),
                "{rebuilt:?}"
            );
            world.count("rebuilt");
            store = Arc::new(reopen(&folders).await);
            unlock(&store).await;
            check(&store, &world, "after the rebuild").await;
            // Jobs without a backup are gone with the database.
            let there: Vec<i64> = sqlx::query_scalar("SELECT id FROM jobs")
                .fetch_all(&store.pool())
                .await
                .unwrap();
            jobs.retain(|job| there.contains(&job.job));
            let disk = world.image_job.load(Ordering::SeqCst);
            if !there.contains(&disk) {
                jobs.push(add_disk(&store, &world, token).await);
                token += 1;
            }
            while jobs.len() < 5 {
                jobs.insert(0, add_job(&store, token).await);
                token += 1;
            }
        }
    }
    let steps = world.steps.load(Ordering::Relaxed);
    println!(
        "{steps} steps in {:?}: {:#?}",
        begun.elapsed(),
        world.counts.lock().unwrap()
    );
}
