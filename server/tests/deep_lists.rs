//! What a running backup holds in memory of the list it has sent. A test program of its own, because
//! it counts every byte its process asks for.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

mod common;
use common::backups::{folder, *};
use hangar_backup_protocol::RunState;

struct Counting;

static HELD: AtomicIsize = AtomicIsize::new(0);

fn count(before: usize, after: usize) {
    let change = after as isize - before as isize;
    HELD.fetch_add(change, Ordering::Relaxed);
}

// SAFETY: everything is passed on to the allocator of the system as it is; only sizes are added up.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(0, layout.size());
        // SAFETY: the caller keeps to what `alloc` asks for.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(layout.size(), 0);
        // SAFETY: `at` came from `System` with this layout.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

#[tokio::test]
async fn a_deeply_nested_folder_takes_little_memory() {
    // `HANGAR_BACKUP_DEPTH=15000` for how it is near the longest path there can be.
    let depth = std::env::var("HANGAR_BACKUP_DEPTH").map_or(3000, |depth| depth.parse().unwrap());
    let folders = Folders::new("deep-list");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    store.put_page(run, 0, vec![folder("/")]).await.unwrap();
    let before = HELD.load(Ordering::Relaxed);
    let (mut path, mut page) = (String::new(), 0);
    for from in (0..depth).step_by(100) {
        let entries = (from..depth.min(from + 100))
            .map(|_| {
                path.push_str("/a");
                folder(&path)
            })
            .collect();
        page += 1;
        store.put_page(run, page, entries).await.unwrap();
    }
    let held = (HELD.load(Ordering::Relaxed) - before) / 1024;
    println!("{depth} folders in each other: {held} KiB");
    assert!(held < 1024, "{held} KiB");
    store
        .finish_run(run, end(RunState::Succeeded, page + 1))
        .await
        .unwrap();
}
