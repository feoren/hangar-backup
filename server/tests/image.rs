//! The image of a source in the store (ADR 0005): the block list is kept like a file list, and the
//! sweep, retention and the checks of a page know its chunks.

use std::sync::Arc;

use hangar_backup_protocol::admin::ImageRestoreRequest;
use hangar_backup_protocol::agent::FEATURE_IMAGE;
use hangar_backup_protocol::disk::DiskId;
use hangar_backup_protocol::image::{
    Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES, MAX_IMAGE_PAGE_BLOCKS,
};
use hangar_backup_protocol::{
    BackupKind, ChunkId, ImageSettings, JobSettings, Method, Retention, RunState, Trigger,
};
use hangar_backup_server::app::App;
use hangar_backup_server::commands::Opened;
use hangar_backup_server::config::Config;
use hangar_backup_server::jobs::JobsError;
use hangar_backup_server::proxies::TrustedProxies;
use hangar_backup_server::store::{NewRun, RunOf, StoreError};

mod common;
use common::backups::*;

const BLOCK: usize = IMAGE_BLOCK_BYTES as usize;

async fn open_app(folders: &Folders) -> Arc<App> {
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
    Arc::new(App::new(store, &config, None).await.unwrap())
}

fn settings(source: &str, keep_last: Option<u32>) -> JobSettings {
    JobSettings {
        name: "Disk".into(),
        enabled: true,
        method: Method::Incremental,
        paths: Vec::new(),
        excludes: Vec::new(),
        schedules: Vec::new(),
        retention: Retention {
            keep_last,
            keep_days: None,
        },
        image: Some(ImageSettings {
            source: source.into(),
            disk: None,
        }),
        hooks: None,
        on_connect: None,
    }
}

/// A device that can write images, with a job for the image of `source`.
async fn add_image_job(app: &App, token: u8, source: &str, keep_last: Option<u32>) -> NewRun {
    let device: i64 = sqlx::query_scalar(
        "INSERT INTO devices (name, platform, os_version, agent_version, token_hash, enrolled_ms,
                              features)
         VALUES ('d', 'linux', '1', '1', ?, 0, ?) RETURNING id",
    )
    .bind([token; 32].as_slice())
    .bind(format!("keep_both,{FEATURE_IMAGE}"))
    .fetch_one(&app.store.pool())
    .await
    .unwrap();
    let job = app
        .jobs
        .create(device, settings(source, keep_last))
        .await
        .unwrap()
        .id;
    NewRun {
        device,
        job,
        kind: BackupKind::Full,
        trigger: Trigger::Manual,
    }
}

/// Bytes that differ from block to block and compress badly.
fn noise(len: usize, seed: u8) -> Vec<u8> {
    let mut state = u32::from(seed).wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

/// The image `bytes` as blocks, the way an agent cuts it.
fn cut(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.chunks(BLOCK).collect()
}

fn page(number: u32, len: usize, first: u64, blocks: Vec<Block>) -> ImagePage {
    ImagePage {
        page: number,
        parts: vec![ImagePart {
            len: len as u64,
            sector: None,
        }],
        first,
        blocks,
    }
}

/// Stores the chunks of every block that is not zeros, and returns the list of all of them.
async fn send(app: &App, run: RunOf, image: &[u8]) -> Vec<Block> {
    let mut blocks = Vec::new();
    for bytes in cut(image) {
        let block = Block::of(bytes);
        if let Block::Chunk(id) = block {
            app.store.put_chunk(run, id, bytes.to_vec()).await.unwrap();
        }
        blocks.push(block);
    }
    blocks
}

/// One backup of `image` in a single page; returns the snapshot.
async fn back_up_image(app: &App, job: NewRun, image: &[u8]) -> i64 {
    let run = start(&app.store, job).await;
    let blocks = send(app, run, image).await;
    let listed = page(0, image.len(), 0, blocks);
    app.store.put_image_page(run, listed).await.unwrap();
    let ended = end(RunState::Succeeded, 1);
    app.store.finish_run(run, ended).await.unwrap();
    run.run
}

/// What a restore would write: the blocks of a snapshot put together.
async fn read_image(app: &App, snapshot: i64) -> Vec<u8> {
    let mut image = Vec::new();
    let mut number = 0;
    while let Some(listed) = app.store.image_page(snapshot, number).await.unwrap() {
        for (block, len) in listed.blocks.iter().zip(listed.lengths()) {
            match block {
                Block::Zero => image.resize(image.len() + len as usize, 0),
                Block::Chunk(id) => {
                    let bytes = app.store.chunk(*id).await.unwrap();
                    assert_eq!(bytes.len(), len as usize);
                    image.extend(bytes);
                }
            }
        }
        number += 1;
    }
    image
}

/// Blocks of every kind: data, zeros, half zeros, and a short last one.
fn sample() -> Vec<u8> {
    let mut image = noise(BLOCK, 1);
    image.extend(vec![0; BLOCK]);
    let mut half = vec![0; BLOCK];
    half[BLOCK / 2..].copy_from_slice(&noise(BLOCK / 2, 2));
    image.extend(half);
    image.extend(noise(BLOCK, 3));
    image.extend(noise(12_345, 4));
    image
}

#[tokio::test]
async fn an_image_is_stored_by_its_blocks_and_read_back_whole() {
    let folders = Folders::new("image-roundtrip");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let image = sample();
    let snapshot = back_up_image(&app, job, &image).await;
    assert!(read_image(&app, snapshot).await == image);
    // One chunk per block with data, none for the block of zeros.
    assert_eq!(folders.files("chunks").len(), 4);
    // A block is a block, wherever it lies: the same data again is the same chunk.
    let again = back_up_image(&app, job, &image).await;
    assert_eq!(folders.files("chunks").len(), 4);
    assert!(read_image(&app, again).await == image);
    // It has blocks and no files to look into.
    assert!(matches!(
        app.store.page(snapshot, 0).await,
        Err(StoreError::ImageSnapshot(_))
    ));
}

#[tokio::test]
async fn every_run_of_an_image_reads_everything_whatever_was_asked() {
    let folders = Folders::new("image-full");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    back_up_image(&app, job, &noise(BLOCK, 9)).await;
    let asked = NewRun {
        kind: BackupKind::Differential,
        ..job
    };
    let started = app.store.start_run(asked, None).await.unwrap();
    assert_eq!(started.kind, BackupKind::Full);
    assert_eq!(started.baseline, None);
    assert_eq!(started.resumes, None);
    let ordered = app
        .commands
        .order_run(job.job, BackupKind::Incremental, 0)
        .await;
    assert!(matches!(ordered, Err(JobsError::Method)));
    assert_eq!(
        app.jobs
            .kind_of_run(job.device, job.job, BackupKind::Differential)
            .await
            .unwrap(),
        BackupKind::Full
    );
}

#[tokio::test]
async fn a_large_image_is_listed_in_several_pages() {
    let folders = Folders::new("image-pages");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let run = start(&app.store, job).await;
    // Just over two pages, all zeros but the last block: the image of a nearly empty disk.
    let blocks = 2 * MAX_IMAGE_PAGE_BLOCKS + 1;
    let len = blocks * BLOCK - 7;
    let data = noise(BLOCK - 7, 5);
    let id = ChunkId::of(&data);
    app.store.put_chunk(run, id, data).await.unwrap();
    let all: Vec<Block> = (0..blocks)
        .map(|index| match index + 1 == blocks {
            true => Block::Chunk(id),
            false => Block::Zero,
        })
        .collect();
    for (number, part) in all.chunks(MAX_IMAGE_PAGE_BLOCKS).enumerate() {
        let first = (number * MAX_IMAGE_PAGE_BLOCKS) as u64;
        let listed = page(number as u32, len, first, part.to_vec());
        app.store.put_image_page(run, listed).await.unwrap();
    }
    app.store
        .finish_run(run, end(RunState::Succeeded, 3))
        .await
        .unwrap();
    let last = app.store.image_page(run.run, 2).await.unwrap().unwrap();
    assert_eq!(last.blocks.len(), 1);
    assert_eq!(last.lengths().collect::<Vec<_>>(), [IMAGE_BLOCK_BYTES - 7]);
    assert!(app.store.image_page(run.run, 3).await.unwrap().is_none());
}

#[tokio::test]
async fn retention_and_the_sweep_keep_what_an_image_names_and_nothing_else() {
    let folders = Folders::new("image-sweep");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", Some(1)).await;
    // Files of another device share the store: their chunks are not the image's business.
    let other = add_job(&app.store, 2).await;
    let files = back_up(&app.store, other, &[b"some file"]).await;

    let first = sample();
    let mut second = first.clone();
    // Block 0 changes; the rest stays.
    second[..BLOCK].copy_from_slice(&noise(BLOCK, 7));
    let old = back_up_image(&app, job, &first).await;
    let new = back_up_image(&app, job, &second).await;
    // 4 blocks of the first image, 1 new, 1 file.
    assert_eq!(folders.files("chunks").len(), 6);

    // Two weeks: `keep_last` never lets go of what is younger.
    sqlx::query("UPDATE runs SET started_ms = started_ms - ? WHERE job_id = ?")
        .bind(30_i64 * 24 * 60 * 60 * 1000)
        .bind(job.job)
        .execute(&app.store.pool())
        .await
        .unwrap();
    app.clean().await;
    let left: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM runs WHERE has_snapshot = 1 ORDER BY id")
            .fetch_all(&app.store.pool())
            .await
            .unwrap();
    // The newest of the job, and the other device's snapshot, which has no rule.
    assert_eq!(left, [files, new]);
    while folders.files("chunks").len() > 5 {
        app.clean().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // Only the block that nothing names any more is gone.
    assert!(read_image(&app, new).await == second);
    assert_eq!(read_back(&app.store, files).await, [b"some file"]);
    assert_eq!(app.sweep_blocked(), None);
    assert!(matches!(
        app.store.image_page(old, 0).await,
        Err(StoreError::NoSnapshot(_))
    ));

    // Once no snapshot names a block, it goes as well; the pages with it.
    app.store.delete_snapshot(new).await.unwrap();
    let begin = std::time::Instant::now();
    while folders.files("chunks").len() > 1 || folders.files("pages").len() > 1 {
        assert!(begin.elapsed() < std::time::Duration::from_secs(120));
        app.clean().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(folders.files("chunks").len(), 1);
    assert_eq!(folders.files("pages").len(), 1);
    assert_eq!(read_back(&app.store, files).await, [b"some file"]);
}

#[tokio::test]
async fn a_list_that_does_not_fit_is_refused_and_the_snapshot_needs_every_block() {
    let folders = Folders::new("image-tampered");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let image = noise(3 * BLOCK + 5, 11);
    let blocks_of = |bytes: &[u8]| cut(bytes).into_iter().map(Block::of).collect::<Vec<_>>();
    let all = blocks_of(&image);

    let run = start(&app.store, job).await;
    send(&app, run, &image).await;
    let put = |page: ImagePage| app.store.put_image_page(run, page);

    // A page begins where the one before it ended.
    let at_one = page(0, image.len(), 1, all[1..].to_vec());
    assert!(matches!(put(at_one).await, Err(StoreError::Order)));
    // It lies inside the image.
    let too_far = page(0, image.len(), 0, [all.clone(), all.clone()].concat());
    assert!(matches!(put(too_far).await, Err(StoreError::Image(_))));
    let nothing = page(0, image.len(), 0, Vec::new());
    assert!(matches!(put(nothing).await, Err(StoreError::Image(_))));
    // Not before the page in front of it.
    let skipped = page(1, image.len(), 2, all[2..].to_vec());
    assert!(matches!(
        put(skipped).await,
        Err(StoreError::PagesMissing(_))
    ));
    // A chunk this device never sent, and one it sent with another length.
    let never = ChunkId::of(b"never sent");
    let unknown = page(0, image.len(), 0, vec![Block::Chunk(never), all[1], all[2]]);
    assert!(matches!(put(unknown).await, Err(StoreError::ChunksMissing)));
    // The last block is 5 bytes long; this chunk was sent as a whole block.
    let wrong_length = page(0, image.len(), 0, vec![all[0], all[1], all[2], all[0]]);
    assert!(matches!(
        put(wrong_length).await,
        Err(StoreError::ChunksMissing)
    ));
    // And a list of files is no list of blocks, nor the other way round.
    let files = vec![file("/a", &[b"x"])];
    assert!(matches!(
        app.store.put_page(run, 0, files).await,
        Err(StoreError::WrongList)
    ));

    // The first page is fine; the next must name the same parts.
    put(page(0, image.len(), 0, all[..2].to_vec()))
        .await
        .unwrap();
    let other_parts = page(1, image.len() + 1, 2, all[2..].to_vec());
    assert!(matches!(put(other_parts).await, Err(StoreError::Order)));
    // It is not a snapshot while blocks are missing.
    let early = app.store.finish_run(run, end(RunState::Succeeded, 1)).await;
    assert!(matches!(early, Err(StoreError::PagesMissing(_))));
    put(page(1, image.len(), 2, all[2..].to_vec()))
        .await
        .unwrap();
    app.store
        .finish_run(run, end(RunState::Succeeded, 2))
        .await
        .unwrap();
    assert!(read_image(&app, run.run).await == image);

    // A chunk another device sent is not one this device may name.
    let thief = add_image_job(&app, 2, "/dev/sdc", None).await;
    let run = start(&app.store, thief).await;
    app.store
        .put_chunk(run, ChunkId::of(b"mine"), b"mine".to_vec())
        .await
        .unwrap();
    let one = page(0, BLOCK, 0, vec![all[0]]);
    assert!(matches!(
        app.store.put_image_page(run, one).await,
        Err(StoreError::ChunksMissing)
    ));
    let empty_run = app.store.finish_run(run, end(RunState::Succeeded, 0)).await;
    assert!(matches!(empty_run, Err(StoreError::PagesMissing(_))));
}

#[tokio::test]
async fn a_run_that_breaks_off_leaves_no_snapshot_and_a_damaged_list_is_not_read() {
    let folders = Folders::new("image-damaged");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let image = noise(2 * BLOCK, 13);
    let run = start(&app.store, job).await;
    let blocks = send(&app, run, &image).await;
    app.store
        .put_image_page(run, page(0, image.len(), 0, blocks))
        .await
        .unwrap();
    app.store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    assert!(matches!(
        app.store.image_page(run.run, 0).await,
        Err(StoreError::NoSnapshot(_))
    ));

    let good = back_up_image(&app, job, &image).await;
    let pages = folders.files("pages");
    assert_eq!(pages.len(), 1, "the same list is stored once");
    let mut bytes = std::fs::read(&pages[0]).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&pages[0], bytes).unwrap();
    assert!(matches!(
        app.store.image_page(good, 0).await,
        Err(StoreError::FileList { .. })
    ));
}

#[tokio::test]
async fn an_agent_without_disks_is_given_no_job_and_no_restore_of_a_whole_disk() {
    let folders = Folders::new("image-disks");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let snapshot = back_up_image(&app, job, &noise(BLOCK, 3)).await;
    let disk = DiskId {
        serial: "S1".into(),
        bytes: 1 << 30,
    };
    let mut whole = settings("/dev/sdb", None);
    if let Some(image) = whole.image.as_mut() {
        image.disk = Some(disk.clone());
    }
    assert!(matches!(
        app.jobs.create(job.device, whole).await,
        Err(JobsError::Unsupported)
    ));
    let request = |overwrite| ImageRestoreRequest {
        device_id: None,
        target: "/dev/sdc".into(),
        overwrite,
        disk: Some(disk.clone()),
    };
    let order = |request| app.commands.order_image_restore(snapshot, request, 1);
    assert!(matches!(
        order(request(false)).await,
        Err(JobsError::Target)
    ));
    assert!(matches!(
        order(request(true)).await,
        Err(JobsError::Unsupported)
    ));
}

#[tokio::test]
async fn a_whole_disk_is_one_disk_for_the_whole_life_of_its_job() {
    let folders = Folders::new("image-whole-disk");
    let app = open_app(&folders).await;
    let device = add_image_job(&app, 1, "/dev/sdz", None).await.device;
    let feature = async |features: &str| {
        let seen = app.devices.seen(device, "0.3.0", features, "", 1);
        seen.await.unwrap();
    };
    feature("image,disks").await;
    let disk = |serial: &str| DiskId {
        serial: serial.into(),
        bytes: 1 << 30,
    };
    let whole = |source: &str, disk: Option<DiskId>| {
        let mut settings = settings(source, None);
        settings.image = Some(ImageSettings {
            source: source.into(),
            disk,
        });
        settings
    };
    for wrong in [
        disk(" "),
        DiskId {
            bytes: 0,
            ..disk("S1")
        },
    ] {
        let refused = app.jobs.create(device, whole("/dev/sda", Some(wrong)));
        assert!(matches!(refused.await, Err(JobsError::Settings(_))));
    }
    let made = app.jobs.create(device, whole("/dev/sda", Some(disk("S1"))));
    let made = made.await.unwrap();

    // After a reboot it can be somewhere else, but it is never another one, nor any at all.
    app.jobs
        .change(made.id, &whole("/dev/sdb", Some(disk("S1"))))
        .await
        .unwrap();
    for other in [Some(disk("S2")), None] {
        assert!(matches!(
            app.jobs.change(made.id, &whole("/dev/sdb", other)).await,
            Err(JobsError::Content)
        ));
    }

    let given = async || -> Vec<i64> {
        let news = app.jobs.news(&app.commands, device, -1, &[]).await;
        let jobs = news.unwrap().unwrap().0.unwrap().jobs;
        jobs.iter().map(|job| job.id).collect()
    };
    assert!(given().await.contains(&made.id));
    feature("image").await;
    assert!(!given().await.contains(&made.id), "an older agent");
    assert_eq!(given().await.len(), 1);
    feature("image,disks").await;

    let job = NewRun {
        device,
        job: made.id,
        kind: BackupKind::Full,
        trigger: Trigger::Manual,
    };
    let snapshot = back_up_image(&app, job, &noise(BLOCK, 3)).await;
    let order = |target: &str, serial: &str, overwrite| {
        let request = ImageRestoreRequest {
            device_id: None,
            target: target.into(),
            overwrite,
            disk: Some(disk(serial)),
        };
        app.commands.order_image_restore(snapshot, request, 1)
    };
    // A disk is always overwritten, so it has to be said.
    let refused = order("/dev/sdc", "S2", false).await;
    assert!(matches!(refused, Err(JobsError::Target)));
    let refused = order("/dev/sdc", "", true).await;
    assert!(matches!(refused, Err(JobsError::Target)));
    let ordered = order("/dev/sdc", "S2", true).await.unwrap();
    let Opened::Image(opened) = app.commands.opened(device, ordered.id, &[]).await.unwrap() else {
        panic!("not an image order");
    };
    assert_eq!(opened.disk, Some(disk("S2")));
    // The disk that is being read is the same one under any name.
    start(&app.store, job).await;
    let refused = order("/dev/sdq", "S1", true).await;
    assert!(matches!(refused, Err(JobsError::InUse)));
    assert!(order("/dev/sdq", "S3", true).await.is_ok());
}

#[tokio::test]
async fn an_image_goes_only_where_the_admin_said_and_never_over_a_source_that_is_read() {
    let folders = Folders::new("image-order");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let snapshot = back_up_image(&app, job, &noise(BLOCK, 3)).await;
    let files = add_job(&app.store, 2).await;
    let files_snapshot = back_up(&app.store, files, &[b"x"]).await;
    let request = |target: &str| ImageRestoreRequest {
        disk: None,
        device_id: None,
        target: target.into(),
        overwrite: false,
    };
    let order = |snapshot, request| app.commands.order_image_restore(snapshot, request, 1);

    assert!(matches!(
        order(files_snapshot, request("/tmp/a.img")).await,
        Err(JobsError::NotImage)
    ));
    assert!(matches!(
        order(snapshot, request("")).await,
        Err(JobsError::Target)
    ));
    assert!(matches!(
        order(snapshot, request("/tmp/\0")).await,
        Err(JobsError::Target)
    ));
    assert!(matches!(
        order(999, request("/tmp/a.img")).await,
        Err(JobsError::Unknown)
    ));
    // Files cannot be taken out of an image the way they are out of a backup of files.
    let files_request = hangar_backup_protocol::admin::RestoreRequest {
        device_id: None,
        paths: Vec::new(),
        target: hangar_backup_protocol::agent::RestoreTarget::Original,
        existing: hangar_backup_protocol::agent::Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    assert!(matches!(
        app.commands.order_restore(snapshot, files_request, 1).await,
        Err(JobsError::IsImage)
    ));

    let first = order(snapshot, request("/tmp/a.img")).await.unwrap();
    let again = order(snapshot, request("/tmp/a.img")).await.unwrap();
    assert_eq!(first.id, again.id, "the same order is one order");
    let other = order(snapshot, request("/tmp/b.img")).await.unwrap();
    assert_ne!(first.id, other.id);
    // The agent can read it, and only as what it is.
    let opened = app
        .commands
        .opened(job.device, first.id, &[])
        .await
        .unwrap();
    let Opened::Image(opened) = opened else {
        panic!("not an image order");
    };
    assert_eq!(
        (opened.snapshot_id, opened.target.as_str()),
        (snapshot, "/tmp/a.img")
    );
    assert!(!opened.overwrite);
    assert!(matches!(
        app.commands.restore(job.device, first.id).await,
        Err(JobsError::Over)
    ));

    // The disk that is being copied is not written to meanwhile.
    start(&app.store, job).await;
    assert!(matches!(
        order(snapshot, request("/dev/sdb")).await,
        Err(JobsError::InUse)
    ));
    assert!(order(snapshot, request("/dev/sdc")).await.is_ok());

    // An agent that does not know images is given no such order.
    sqlx::query("UPDATE devices SET features = 'keep_both' WHERE id = ?")
        .bind(job.device)
        .execute(&app.store.pool())
        .await
        .unwrap();
    assert!(matches!(
        order(snapshot, request("/tmp/c.img")).await,
        Err(JobsError::Unsupported)
    ));
}

#[tokio::test]
async fn an_agent_that_does_not_know_images_is_not_given_their_jobs() {
    let folders = Folders::new("image-features");
    let app = open_app(&folders).await;
    let device: i64 = sqlx::query_scalar(
        "INSERT INTO devices (name, platform, os_version, agent_version, token_hash, enrolled_ms)
         VALUES ('d', 'linux', '1', '1', ?, 0) RETURNING id",
    )
    .bind([1u8; 32].as_slice())
    .fetch_one(&app.store.pool())
    .await
    .unwrap();
    let created = app.jobs.create(device, settings("/dev/sdb", None)).await;
    assert!(matches!(created, Err(JobsError::Unsupported)));

    app.devices
        .seen(device, "0.1.0", "keep_both,image", "", 1)
        .await
        .unwrap();
    let job = app
        .jobs
        .create(device, settings("/dev/sdb", None))
        .await
        .unwrap();
    let (config, _) = app
        .jobs
        .news(&app.commands, device, -1, &[])
        .await
        .unwrap()
        .unwrap();
    let config = config.unwrap();
    assert_eq!(config.jobs, std::slice::from_ref(&job));

    // The agent goes back to an older version: it gets the config without the job, and the one it
    // gets back when it is new again.
    app.devices
        .seen(device, "0.0.9", "keep_both", "", 2)
        .await
        .unwrap();
    let (older, _) = app
        .jobs
        .news(&app.commands, device, config.revision, &[])
        .await
        .unwrap()
        .unwrap();
    let older = older.expect("the revision changed with the features");
    assert!(older.jobs.is_empty());
    app.devices
        .seen(device, "0.1.0", "keep_both,image", "", 3)
        .await
        .unwrap();
    let (newer, _) = app
        .jobs
        .news(&app.commands, device, older.revision, &[])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(newer.unwrap().jobs, std::slice::from_ref(&job));

    // A job keeps to what it backs up.
    let mut files = settings("/dev/sdb", None);
    files.image = None;
    files.paths = vec!["/home".into()];
    assert!(matches!(
        app.jobs.change(job.id, &files).await,
        Err(JobsError::Content)
    ));
}

/// The manifest and the pages are all that is left of the database: the image comes back from them,
/// and the device is not asked for blocks it has sent already.
#[tokio::test]
async fn an_image_survives_a_rebuilt_database() {
    let folders = Folders::new("image-rebuild");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, "/dev/sdb", None).await;
    let image = sample();
    let snapshot = back_up_image(&app, job, &image).await;
    Arc::into_inner(app).unwrap().store.close().await;
    std::fs::remove_file(folders.data().join(DATABASE)).unwrap();
    let rebuilt = hangar_backup_server::store::Store::rebuild(&folders.data(), &folders.config())
        .await
        .unwrap();
    assert_eq!((rebuilt.snapshots, rebuilt.damaged.is_empty()), (1, true));

    let app = open_app(&folders).await;
    assert!(read_image(&app, snapshot).await == image);
    // The chunks of the image count as sent by the device that made it.
    let run = start(&app.store, job).await;
    let ids: Vec<ChunkId> = cut(&image)
        .into_iter()
        .filter_map(|bytes| match Block::of(bytes) {
            Block::Chunk(id) => Some(id),
            Block::Zero => None,
        })
        .collect();
    // A new run of an image reads everything, so what is known is looked at again; it is all there.
    assert!(app.store.missing_chunks(run, ids).await.unwrap().is_empty());
}

/// On Windows `C:\Disk.img` and `c:/disk.img` are one file.
#[tokio::test]
async fn windows_names_of_one_source_are_the_same_name() {
    let folders = Folders::new("image-windows-names");
    let app = open_app(&folders).await;
    let job = add_image_job(&app, 1, r"C:\Images\Disk.img", None).await;
    let snapshot = back_up_image(&app, job, &noise(BLOCK, 3)).await;
    start(&app.store, job).await;
    let request = |target: &str| ImageRestoreRequest {
        disk: None,
        device_id: None,
        target: target.into(),
        overwrite: true,
    };
    // A Linux device tells names by their bytes.
    assert!(app
        .commands
        .order_image_restore(snapshot, request("c:/images/disk.img"), 1)
        .await
        .is_ok());
    sqlx::query("UPDATE devices SET platform = 'windows' WHERE id = ?")
        .bind(job.device)
        .execute(&app.store.pool())
        .await
        .unwrap();
    for target in [
        "c:/images/disk.img",
        r"c:\IMAGES\disk.IMG",
        r"C:\Images\Disk.img",
    ] {
        let ordered = app
            .commands
            .order_image_restore(snapshot, request(target), 1)
            .await;
        assert!(matches!(ordered, Err(JobsError::InUse)), "{target}");
    }
    let other = app
        .commands
        .order_image_restore(snapshot, request(r"C:\Images\Other.img"), 1)
        .await;
    assert!(other.is_ok());
}
