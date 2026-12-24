//! What the largest folders of an image take of the server's memory. Alone in its program: everything
//! that is allocated is counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::images::{crowd, escaped, records, Named, Setup};
use common::{root, Server};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes on to the allocator of the system as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(now, Relaxed);
        // SAFETY: whoever calls keeps to the contract, which is the same.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, place: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Relaxed);
        // SAFETY: as above; `place` comes from `alloc`, so from the system.
        unsafe { System.dealloc(place, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Starts to measure; the answer tells the MiB at most since then.
fn measure() -> impl Fn() -> usize {
    let before = NOW.load(Relaxed);
    PEAK.store(before, Relaxed);
    move || PEAK.load(Relaxed).saturating_sub(before) >> 20
}

const FOLDERS: usize = 3;
const LAST: usize = 149;

/// Folders within each other, each with `count` names of the longest kind.
async fn setup(test: &str, count: usize) -> Setup {
    let mut image = common::images::list_of_unknown(16, 1);
    assert_eq!(records(&image).len(), LAST + 1);
    let names = (0..count).map(|at| Named {
        name: format!("{at:08}{}", "\u{9577}".repeat(247)),
        space: 1,
        // The folders first, then one small file again and again.
        record: if at < FOLDERS { LAST - at } else { 1 },
    });
    crowd(&mut image, FOLDERS, names);
    let hold = Duration::from_millis(50);
    let server = Server::start_in(&root(test), false, hold).await;
    Setup::on(server, test, &image).await.0
}

/// Reads an answer and keeps only its first line and its end.
async fn take(setup: &Setup, route: &str) -> (String, Vec<u8>) {
    let request = format!(
        "GET /api/v1/snapshots/{}/image/{route} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
         x-hangar-backup: 1\r\nCookie: {}\r\n\r\n",
        setup.snapshot, setup.cookie
    );
    let mut stream = TcpStream::connect(setup.server.address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut part = vec![0; 64 * 1024];
    let (mut first, mut last) = (String::new(), Vec::new());
    loop {
        let len = stream.read(&mut part).await.unwrap();
        if len == 0 {
            return (first, last);
        }
        if first.is_empty() {
            first = String::from_utf8_lossy(&part[..12]).into_owned();
        }
        last.extend(&part[..len]);
        last.drain(..last.len().saturating_sub(5));
    }
}

async fn check(test: &str, count: usize, fits: bool) {
    let setup = setup(test, count).await;
    let path = escaped(&format!("/many/file number {LAST:06}.txt"));
    let query = format!("partition=0&path={path}");

    let peak = measure();
    let answer = setup.get(&format!("entries?{query}")).await;
    let list = peak();
    println!("{count} names, list: {} and {list} MiB", answer.status);
    if fits {
        assert_eq!(answer.status, 200, "{}", answer.text);
        assert_eq!(answer.body["entries"].as_array().unwrap().len(), 1000);
        assert_ne!(answer.body["next"], Value::Null);
    } else {
        assert_eq!((answer.status, answer.code()), (409, "image_limit"));
    }
    drop(answer);

    let peak = measure();
    let (status, end) = take(&setup, &format!("zip?{query}")).await;
    let zip = peak();
    println!("{count} names, ZIP: {status} and {zip} MiB");
    if fits {
        assert_eq!((&*status, &*end), ("HTTP/1.1 200", &b"0\r\n\r\n"[..]));
    } else {
        assert_eq!(status, "HTTP/1.1 409");
    }
    // One of each at once, and the container has 1 GiB for everything.
    assert!(list <= 110, "{list} MiB");
    assert!(zip <= 150, "{zip} MiB");
    setup.server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_largest_folders_take_a_small_part_of_the_memory() {
    // As many as there is room for, and more.
    check("image-memory-full", 58_000, true).await;
    check("image-memory-over", 100_000, false).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes minutes and must run alone"]
async fn half_a_million_of_the_longest_names_take_no_more() {
    check("image-memory-most", 490_000, false).await;
}
