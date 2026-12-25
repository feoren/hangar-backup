//! What downloads and previews that nobody reads take of the server's memory, and that one member
//! cannot take all of it. Alone in its program: everything that is allocated is counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use hangar_backup_protocol::RunState;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

mod common;
use common::backups::{add_job, end, file, home, put, start};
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

const CHUNK: usize = 4 * 1024 * 1024;
const CHUNKS: usize = 12;

/// Begins to read an answer: its status and code, and the connection, on which nothing more is read.
async fn open(server: &Server, method: &str, path: &str, cookie: &str) -> (u16, String, TcpStream) {
    ask(server.address, method, path, cookie).await
}

async fn ask(
    address: SocketAddr,
    method: &str,
    path: &str,
    cookie: &str,
) -> (u16, String, TcpStream) {
    let request = format!(
        "{method} /api/v1{path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\
         x-hangar-backup: 1\r\nCookie: {cookie}\r\n\r\n"
    );
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    let head = String::from_utf8(head).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let code = head
        .lines()
        .find_map(|line| line.strip_prefix("x-error-code: "));
    (status, code.unwrap_or_default().to_owned(), stream)
}

#[tokio::test(flavor = "multi_thread")]
async fn one_member_cannot_fill_the_memory_with_downloads() {
    let hold = Duration::from_millis(50);
    let folder = root("download-memory");
    // Measuring the backups reads lists as well, which is not what is counted here.
    let server = Server::start_fully(&folder, false, None, hold, |app| {
        app.housekeeping = Duration::from_secs(60 * 60);
    })
    .await;
    let admin = server.set_up().await;
    let store = &server.app.store;
    let job = add_job(store, 1).await;
    let run = start(store, job).await;
    let mut contents = vec![vec![0; CHUNK]; CHUNKS];
    for content in &mut contents {
        getrandom::fill(content).unwrap();
    }
    // Looks like a picture.
    let head = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\x0f\xa0\0\0\x0b\xb8";
    contents[0][..head.len()].copy_from_slice(head);
    for content in &contents {
        put(store, run, content).await.unwrap();
    }
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let mut entries = home();
    entries.push(file("/home/me/large.png", &contents));
    store.put_page(run, 0, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    // As many parts as an agent makes of a file at most, whose list alone is 25 MB.
    let crumbs = start(store, job).await;
    put(store, crumbs, b"x").await.unwrap();
    let mut entries = home();
    store
        .put_page(crumbs, 0, std::mem::take(&mut entries))
        .await
        .unwrap();
    let parts: Vec<&[u8]> = vec![b"x"; 600_000];
    store
        .put_page(crumbs, 1, vec![file("/home/me/crumbs", &parts)])
        .await
        .unwrap();
    drop(parts);
    store
        .finish_run(crumbs, end(RunState::Succeeded, 2))
        .await
        .unwrap();
    let (_, member) = server.member(&admin, "Anna", &[job.device]).await;

    // As many files as a browser opens connections to one server; it shows one or two previews.
    for (route, least) in [("file", 6), ("preview", 4)] {
        let path = format!("/snapshots/{}/{route}?path=/home/me/large.png", run.run);
        let before = NOW.load(Relaxed);
        PEAK.store(before, Relaxed);
        let mut asking = JoinSet::new();
        for _ in 0..60 {
            let (address, path, member) = (server.address, path.clone(), member.clone());
            asking.spawn(async move { ask(address, "GET", &path, &member).await });
        }
        let all = asking.join_all().await;
        // Until everything that is read ahead is.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let peak = PEAK.load(Relaxed).saturating_sub(before) >> 20;
        let begun = all.iter().filter(|(status, ..)| *status == 200).count();
        println!("{route}: {begun} of 60 and {peak} MiB");
        assert!(peak <= 100, "{peak} MiB");
        assert!((least..60).contains(&begun), "{begun}");
        for (status, code, _) in &all {
            assert!(*status == 200 || (*status, &**code) == (503, "busy"));
        }

        let (status, code, _) = open(&server, "HEAD", &path, &member).await;
        assert_eq!((status, &*code), (503, "busy"));
        let (status, ..) = open(&server, "GET", &path, &admin).await;
        assert_eq!(status, 200, "one member keeps the admin out");
        drop(all);

        // The places come back, and HEAD takes none.
        let mut asked = 0;
        while open(&server, "HEAD", &path, &member).await.0 != 200 {
            asked += 1;
            assert!(asked < 100, "nothing is given back");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (status, _, mut stream) = open(&server, "GET", &path, &member).await;
        assert_eq!(status, 200);
        let mut whole = Vec::new();
        stream.read_to_end(&mut whole).await.unwrap();
        assert!(whole == contents.concat(), "it is not the file");
    }

    // Whoever waits for room keeps the place of the list that is in memory meanwhile.
    for (route, more) in [("file", 40), ("preview", 10)] {
        let path = format!("/snapshots/{}/{route}?path=/home/me/crumbs", crumbs.run);
        let before = NOW.load(Relaxed);
        PEAK.store(before, Relaxed);
        let first = open(&server, "GET", &path, &member).await;
        assert_eq!(first.0, 200);
        let one = PEAK.load(Relaxed).saturating_sub(before) >> 20;
        let mut asking = JoinSet::new();
        for _ in 0..more {
            let (address, path, member) = (server.address, path.clone(), member.clone());
            asking.spawn(async move { ask(address, "GET", &path, &member).await });
        }
        let all = asking.join_all().await;
        let peak = PEAK.load(Relaxed).saturating_sub(before) >> 20;
        let begun = all.iter().filter(|(status, ..)| *status == 200).count();
        println!("{route} of many parts: {one} MiB for one, {begun} of {more} more and {peak} MiB");
        assert!(peak <= 3 * one + 25, "{peak} MiB, {one} for one");
        drop((first, all));
        while server.app.downloads.free() < 75 * 1024 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    // Nor all ZIPs: one is what a member has, and the last place is the admin's.
    let (_, other) = server.member(&admin, "Ben", &[job.device]).await;
    let path = format!("/snapshots/{}/zip", run.run);
    let (status, _, first) = open(&server, "GET", &path, &member).await;
    assert_eq!(status, 200);
    for (method, cookie) in [("GET", &member), ("HEAD", &member), ("GET", &other)] {
        let (status, code, _) = open(&server, method, &path, cookie).await;
        assert_eq!((status, &*code), (503, "busy"));
    }
    let (status, ..) = open(&server, "GET", &path, &admin).await;
    assert_eq!(status, 200, "a member keeps the admin out");
    drop(first);
    let mut asked = 0;
    while open(&server, "GET", &path, &other).await.0 != 200 {
        asked += 1;
        assert!(asked < 100, "the place is not given back");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Until the last ones are through.
    while server.app.zips.free() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.stop().await;
}
