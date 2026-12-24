//! A download from the browser that cannot be finished must end as an error, never as something
//! that looks like the whole file: also when the server stops, and also behind a proxy that asks
//! with HTTP/1.0, as nginx does unless told otherwise.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hangar_backup_protocol::RunState;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::backups::*;
use common::{root, Server};

const FILES: u32 = 40;

fn content(seed: u32) -> Vec<u8> {
    let mut state = seed.wrapping_mul(2_654_435_761) | 1;
    (0..500_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

/// A server without TLS, as behind a reverse proxy, with a snapshot of `FILES` files. Also the one in
/// the middle, as it lies in the store.
async fn setup(test: &str) -> (Server, String, i64, PathBuf) {
    let server = Server::start_in(&root(test), false, Duration::from_millis(50)).await;
    let cookie = server.set_up().await;
    let store = &server.app.store;
    let run = start(store, add_job(store, 1).await).await;
    let chunks = common::folder_of(test).join("data/chunks");
    let mut before = BTreeMap::new();
    let mut middle = None;
    let mut entries = home();
    for index in 0..FILES {
        let bytes = content(index);
        if index == FILES / 2 {
            before = tree(&chunks);
        }
        put(store, run, &bytes).await.unwrap();
        if index == FILES / 2 {
            let mut names = tree(&chunks).into_keys();
            middle = names.find(|name| !before.contains_key(name));
        }
        entries.push(file(&format!("/home/me/{index:03}"), &[&bytes]));
    }
    store.put_page(run, 0, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    (server, cookie, run.run, chunks.join(middle.unwrap()))
}

async fn ask(server: &Server, version: &str, path: &str, cookie: &str) -> TcpStream {
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    let request = format!(
        "GET /api/v1{path} HTTP/{version}\r\nHost: {}\r\nConnection: close\r\n\
         Cookie: {cookie}\r\n\r\n",
        server.address
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
}

/// Whether a client has to take what came for the whole answer: the length that was announced
/// arrived, the last chunk came, or nothing says where the end is and the line closed quietly.
fn looks_whole(answer: &[u8], closed_quietly: bool) -> bool {
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&answer[..end]).to_ascii_lowercase();
    let body = &answer[end + 4..];
    if let Some(line) = head.lines().find(|l| l.starts_with("content-length:")) {
        let promised: usize = line[15..].trim().parse().unwrap();
        return body.len() >= promised;
    }
    if head.contains("transfer-encoding: chunked") {
        return body.ends_with(b"0\r\n\r\n");
    }
    closed_quietly
}

/// Reads a little, lets `meanwhile` happen and reads the rest.
async fn read_around(
    mut stream: TcpStream,
    meanwhile: impl std::future::Future<Output = ()>,
) -> (Vec<u8>, bool) {
    let mut answer = vec![0; 100_000];
    stream.read_exact(&mut answer).await.unwrap();
    meanwhile.await;
    let quietly = stream.read_to_end(&mut answer).await.is_ok();
    (answer, quietly)
}

fn damage(stored: &Path) {
    let length = std::fs::read(stored).unwrap().len();
    std::fs::write(stored, vec![0x5a; length]).unwrap();
}

#[tokio::test]
async fn a_zip_the_server_cannot_finish_does_not_end_like_a_whole_one() {
    let (server, cookie, snapshot, middle) = setup("cut-zip-1-1").await;
    damage(&middle);
    let path = format!("/snapshots/{snapshot}/zip");
    let stream = ask(&server, "1.1", &path, &cookie).await;
    let (answer, quietly) = read_around(stream, async {}).await;
    assert!(!looks_whole(&answer, quietly));
    server.stop().await;
}

/// The same, asked as by nginx with `proxy_http_version 1.0`: HTTP/1.0 could not tell a broken
/// archive from a whole one, so there is none at all, damaged or not. A file has its length and
/// still comes.
#[tokio::test]
async fn a_zip_is_refused_over_http_1_0_and_says_what_to_set() {
    let (server, cookie, snapshot, middle) = setup("cut-zip-1-0").await;
    let zip = format!("/snapshots/{snapshot}/zip");
    for damaged in [false, true] {
        if damaged {
            damage(&middle);
        }
        let mut answer = Vec::new();
        let mut stream = ask(&server, "1.0", &zip, &cookie).await;
        stream.read_to_end(&mut answer).await.unwrap();
        let answer = String::from_utf8_lossy(&answer);
        assert!(answer.starts_with("HTTP/1.0 505 "), "{answer}");
        assert!(answer.contains(r#""code":"http_version""#), "{answer}");
        assert!(answer.contains("proxy_http_version 1.1"), "{answer}");
    }
    let file = format!("/snapshots/{snapshot}/file?path=/home/me/000");
    let stream = ask(&server, "1.0", &file, &cookie).await;
    let (answer, quietly) = read_around(stream, async {}).await;
    assert!(answer.starts_with(b"HTTP/1.0 200 "));
    assert!(looks_whole(&answer, quietly) && answer.len() > 500_000);
    server.stop().await;
}

#[tokio::test]
async fn a_zip_and_a_file_cut_by_a_stopping_server_do_not_look_whole() {
    for name in ["zip", "file?path=/home/me/000"] {
        let test = format!("cut-stop-{}", &name[..3]);
        let (server, cookie, snapshot, _) = setup(&test).await;
        let path = format!("/snapshots/{snapshot}/{name}");
        let stream = ask(&server, "1.1", &path, &cookie).await;
        let (stop, running) = (server.stop, server.running);
        let (answer, quietly) = read_around(stream, async {
            let _ = stop.send(());
        })
        .await;
        running.await.unwrap();
        // The server may finish what it has begun; then all of it has to be there.
        if looks_whole(&answer, quietly) {
            let whole = if name == "zip" {
                FILES as usize * 500_000
            } else {
                500_000
            };
            assert!(answer.len() > whole, "{name}: {} bytes", answer.len());
        }
    }
}
