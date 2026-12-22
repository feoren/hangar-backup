//! The image of a source and the way back, with the real server: what is written back must be the
//! source, byte for byte, and nothing may be written anywhere the admin did not say.

use std::fs;
use std::path::Path;

use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::image::{Block, IMAGE_BLOCK_BYTES};
use hangar_backup_protocol::{ChunkId, RunState};

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

const BLOCK: usize = IMAGE_BLOCK_BYTES as usize;

/// 50 MiB and a short last block, with every kind of block: data, runs of zeros, a block that is
/// half zeros, and the same data twice.
fn make_source() -> Vec<u8> {
    let mut image = Vec::new();
    for index in 0..50u64 {
        let block = match index {
            5..=12 => vec![0; BLOCK],
            20 => {
                let mut half = vec![0; BLOCK];
                half[BLOCK / 2..].copy_from_slice(&noise(BLOCK / 2, 99));
                half
            }
            // The same as block 30.
            31 => noise(BLOCK, 31),
            _ => noise(BLOCK, index + 1),
        };
        image.extend(block);
    }
    image.extend(noise(12_345, 77));
    image
}

/// The chunks a run has to send for `image`, as the server counts them: each different block of
/// data once.
fn unique_data(image: &[u8]) -> u64 {
    let mut seen = std::collections::HashSet::new();
    let mut bytes = 0;
    for block in image.chunks(BLOCK) {
        if let Block::Chunk(id) = Block::of(block) {
            if seen.insert(id) {
                bytes += block.len() as u64;
            }
        }
    }
    bytes
}

fn hash(bytes: &[u8]) -> ChunkId {
    ChunkId::of(bytes)
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

async fn restored(server: &Server, command: i64) -> (u64, u64) {
    match server.answer(command).await {
        CommandResult::Restored {
            files,
            bytes,
            failed: 0,
            warnings,
            ..
        } => {
            assert!(warnings.is_empty());
            (files, bytes)
        }
        other => panic!("{other:?}"),
    }
}

async fn refused(server: &Server, command: i64) -> String {
    match server.answer(command).await {
        CommandResult::Failed { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_image_comes_back_byte_for_byte_and_a_later_run_sends_only_what_changed() {
    let dir = TempDir::new("image");
    let root = dir.path();
    let source = root.join("disk.img");
    let mut image = make_source();
    fs::write(&source, &image).unwrap();
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let job = server.image_job(text(&source)).await;

    server.order(job).await;
    let first = server.ended(1).await;
    assert_eq!(first.state, RunState::Succeeded);
    assert!(first.image);
    let len = image.len() as u64;
    assert_eq!((first.stats.files, first.stats.bytes), (1, len));
    assert_eq!(
        first.stats.bytes_read, len,
        "every run reads the whole source"
    );
    assert_eq!(first.stats.bytes_uploaded, unique_data(&image));
    assert!(server.read_image(first.id).await == image);

    // Back into a new file, which has the source's size and content.
    let target = root.join("restored.img");
    let command = server
        .order_image_restore(first.id, text(&target), false)
        .await;
    assert_eq!(restored(&server, command).await, (1, len));
    assert!(hash(&fs::read(&target).unwrap()) == hash(&image));
    let leftovers: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        leftovers
            .iter()
            .all(|name| !name.to_str().unwrap().ends_with(".tmp")),
        "{leftovers:?}"
    );

    // A few blocks change: data to other data, zeros to data, data to zeros, and the short end.
    let original = image.clone();
    let mut new_data = 0u64;
    let mut change = |image: &mut Vec<u8>, block: usize, with: Vec<u8>| {
        if !with.iter().all(|byte| *byte == 0) {
            new_data += with.len() as u64;
        }
        image[block * BLOCK..block * BLOCK + with.len()].copy_from_slice(&with);
    };
    change(&mut image, 2, noise(BLOCK, 1001));
    change(&mut image, 7, noise(BLOCK, 1002));
    change(&mut image, 3, vec![0; BLOCK]);
    let tail = image.len() - 50 * BLOCK;
    change(&mut image, 50, noise(tail, 1003));
    fs::write(&source, &image).unwrap();

    server.order(job).await;
    let second = server.ended(2).await;
    assert_eq!(second.state, RunState::Succeeded);
    assert_eq!(second.stats.bytes_read, len);
    assert_eq!(
        second.stats.bytes_uploaded, new_data,
        "only the changed blocks travel"
    );
    assert!(server.read_image(second.id).await == image);

    // Both snapshots come back as they were.
    let newer = root.join("newer.img");
    let command = server
        .order_image_restore(second.id, text(&newer), false)
        .await;
    assert_eq!(restored(&server, command).await, (1, len));
    assert!(hash(&fs::read(&newer).unwrap()) == hash(&image));
    let older = root.join("older.img");
    let command = server
        .order_image_restore(first.id, text(&older), false)
        .await;
    restored(&server, command).await;
    assert!(hash(&fs::read(&older).unwrap()) == hash(&original));

    // The sweep leaves what the newer image names while the older one is gone, and then nothing.
    server.app.store.delete_snapshot(first.id).await.unwrap();
    let expected = {
        let mut seen = std::collections::HashSet::new();
        image
            .chunks(BLOCK)
            .filter_map(|block| match Block::of(block) {
                Block::Chunk(id) => seen.insert(id).then_some(()),
                Block::Zero => None,
            })
            .count()
    };
    for _ in 0..200 {
        server.app.clean().await;
        if chunk_files(root).len() == expected {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(chunk_files(root).len(), expected);
    assert!(server.read_image(second.id).await == image);
    let again = root.join("again.img");
    let command = server
        .order_image_restore(second.id, text(&again), false)
        .await;
    restored(&server, command).await;
    assert!(hash(&fs::read(&again).unwrap()) == hash(&image));
    server.app.store.delete_snapshot(second.id).await.unwrap();
    for _ in 0..200 {
        server.app.clean().await;
        if chunk_files(root).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(chunk_files(root).is_empty());

    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_image_is_written_only_where_the_admin_said_and_only_if_it_fits() {
    let dir = TempDir::new("image-target");
    let root = dir.path();
    let source = root.join("disk.img");
    let image = noise(3 * BLOCK + 99, 5);
    fs::write(&source, &image).unwrap();
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let job = server.image_job(text(&source)).await;
    let snapshot = server.back_up(job).await;
    let len = image.len() as u64;

    // What is there is not touched without a yes, and not at all when it is too small.
    let precious = root.join("precious.img");
    fs::write(&precious, noise(len as usize, 6)).unwrap();
    let before = fs::read(&precious).unwrap();
    let command = server
        .order_image_restore(snapshot, text(&precious), false)
        .await;
    assert!(refused(&server, command).await.contains("already"));
    assert!(fs::read(&precious).unwrap() == before);

    let small = root.join("small.img");
    fs::write(&small, vec![9u8; image.len() - 1]).unwrap();
    let command = server
        .order_image_restore(snapshot, text(&small), true)
        .await;
    assert!(refused(&server, command).await.contains("needs"));
    assert_eq!(fs::read(&small).unwrap(), vec![9u8; image.len() - 1]);

    // No folder, no file; and nothing half written is left where there was nothing.
    let nowhere = root.join("none").join("a.img");
    let command = server
        .order_image_restore(snapshot, text(&nowhere), true)
        .await;
    assert!(refused(&server, command).await.contains("folder"));
    assert!(!root.join("none").exists());

    // A device is not written to, whatever the order says: nobody has locked it or looked whether
    // the system lives on it.
    for device in [r"\\.\PhysicalDrive1", "/dev/sdb", "/dev/null"] {
        let command = server.order_image_restore(snapshot, device, true).await;
        assert!(
            refused(&server, command).await.contains("device"),
            "{device}"
        );
    }

    // A folder, which is no target.
    let command = server.order_image_restore(snapshot, text(root), true).await;
    refused(&server, command).await;

    // With a yes the image goes in; a larger target keeps what lies behind it.
    let larger = root.join("larger.img");
    let mut old = vec![0xAAu8; image.len() + 1000];
    fs::write(&larger, &old).unwrap();
    let command = server
        .order_image_restore(snapshot, text(&larger), true)
        .await;
    assert_eq!(restored(&server, command).await, (1, len));
    old[..image.len()].copy_from_slice(&image);
    assert!(fs::read(&larger).unwrap() == old);

    // The same size, written over with something else, comes back as the image.
    fs::write(&precious, noise(len as usize, 7)).unwrap();
    let command = server
        .order_image_restore(snapshot, text(&precious), true)
        .await;
    restored(&server, command).await;
    assert!(fs::read(&precious).unwrap() == image);

    // A source that is read is not written to while it is read: the server refuses the order, and
    // the agent would too (see `image.rs`).
    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_backup_is_never_restored_and_leaves_no_file() {
    let dir = TempDir::new("image-damaged");
    let root = dir.path();
    let source = root.join("disk.img");
    let image = noise(2 * BLOCK, 8);
    fs::write(&source, &image).unwrap();
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let job = server.image_job(text(&source)).await;
    let snapshot = server.back_up(job).await;

    let mut chunks = chunk_files(root);
    chunks.sort();
    let mut bytes = fs::read(&chunks[0]).unwrap();
    bytes[1000] ^= 1;
    fs::write(&chunks[0], bytes).unwrap();
    let target = root.join("restored.img");
    let command = server
        .order_image_restore(snapshot, text(&target), false)
        .await;
    assert!(refused(&server, command).await.contains("damaged"));
    let names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        !names
            .iter()
            .any(|name| name.to_str().unwrap().starts_with("restored")),
        "{names:?}"
    );

    // A damaged list is as bad.
    let mut pages: Vec<_> = fs::read_dir(root.join("server/data/pages"))
        .unwrap()
        .flat_map(|folder| fs::read_dir(folder.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .collect();
    pages.sort();
    let mut bytes = fs::read(&pages[0]).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    fs::write(&pages[0], bytes).unwrap();
    let command = server
        .order_image_restore(snapshot, text(&target), false)
        .await;
    refused(&server, command).await;
    assert!(!target.exists());

    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_that_cannot_be_read_fails_the_run() {
    let dir = TempDir::new("image-source");
    let root = dir.path();
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    // Not there, a folder, and nothing in it: none of them is an image.
    for (index, source) in [
        root.join("missing.img"),
        root.to_owned(),
        root.join("empty.img"),
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(root.join("empty.img"), b"").unwrap();
        let job = server.image_job(text(&source)).await;
        server.order(job).await;
        let run = server.ended(index + 1).await;
        assert_eq!(run.state, RunState::Failed, "{source:?}");
        assert!(!run.restorable);
    }
    agent.stop().await.unwrap();
    server.stop().await;
}
