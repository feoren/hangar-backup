//! Looking at a file without downloading it: the content decides, never the name, and nothing runs.

use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind, RunState};
use serde_json::Value;

mod common;
use common::backups::*;
use common::{Answer, Server};

struct Setup {
    server: Server,
    cookie: String,
    snapshot: i64,
}

impl Setup {
    async fn new(test: &str, files: Vec<Entry>, contents: &[&[u8]]) -> Self {
        let server = Server::start(test).await;
        let cookie = server.set_up().await;
        let store = &server.app.store;
        let run = start(store, add_job(store, 1).await).await;
        for content in contents {
            put(store, run, content).await.unwrap();
        }
        let entries = [home(), files].concat();
        store.put_page(run, 0, entries).await.unwrap();
        let end = end(RunState::Succeeded, 1);
        store.finish_run(run, end).await.unwrap();
        Self {
            server,
            cookie,
            snapshot: run.run,
        }
    }

    async fn show(&self, name: &str) -> Answer {
        let path = format!("/snapshots/{}/preview?path=/home/me/{name}", self.snapshot);
        self.server
            .web("GET", &path, &self.cookie, Value::Null)
            .await
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x01and the rest";
const HTML: &[u8] = b"<!DOCTYPE html><script>alert(1)</script>";
const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>";

#[tokio::test]
async fn the_content_decides_and_nothing_runs() {
    let contents: [&[u8]; 6] = [
        PNG,
        HTML,
        SVG,
        b"%PDF-1.7 and the rest",
        b"MZ\0\x01 a program",
        b"\xff\xfeA\0\xc4\0",
    ];
    let names = ["a", "b.png", "c.svg", "d.txt", "e.html", "f"];
    let files = names
        .iter()
        .zip(contents)
        .map(|(name, content)| file(&format!("/home/me/{name}"), &[content]));
    let mut files: Vec<_> = files.collect();
    files.push(file("/home/me/g", &[]));
    let setup = Setup::new("preview", files, &contents).await;
    for (name, media, body) in [
        ("a", "image/png", PNG),
        ("b.png", "text/plain; charset=utf-8", HTML),
        ("c.svg", "text/plain; charset=utf-8", SVG),
        ("d.txt", "application/pdf", contents[3]),
        ("f", "text/plain; charset=utf-8", "AÄ".as_bytes()),
        ("g", "text/plain; charset=utf-8", b""),
    ] {
        let shown = setup.show(name).await;
        assert_eq!((shown.status, &shown.bytes[..]), (200, body), "{name}");
        assert_eq!(shown.header("content-type"), Some(media), "{name}");
        assert_eq!(shown.header("x-content-type-options"), Some("nosniff"));
        let policy = shown.header("content-security-policy").unwrap();
        assert!(policy.contains("default-src 'none'"), "{policy}");
        assert!(policy.contains("frame-ancestors 'self'"), "{policy}");
        assert_eq!(policy.contains("sandbox"), name != "d.txt", "{policy}");
        assert_eq!(
            shown
                .head
                .to_lowercase()
                .matches("content-security-policy")
                .count(),
            1,
            "a second one would be added to it"
        );
        assert_ne!(shown.header("x-frame-options"), Some("DENY"));
        let place = shown.header("content-disposition").unwrap();
        assert_eq!(place, format!("inline; filename*=UTF-8''{name}"));
        assert!(shown.header("cache-control").unwrap().contains("no-store"));
        assert_eq!(shown.header("hangar-backup-cut"), None);
    }
    let program = setup.show("e.html").await;
    assert_eq!((program.status, program.code()), (415, "no_preview"));
    assert_eq!(setup.show("missing").await.status, 404);
    let path = format!("/snapshots/{}/preview?path=/home/me", setup.snapshot);
    let folder = setup.server.web("GET", &path, &setup.cookie, Value::Null);
    assert_eq!(folder.await.status, 404);
    let nobody = setup.server.web("GET", &path, "", Value::Null).await;
    assert_eq!(nobody.status, 401);
    setup.server.stop().await;
}

/// A file made of one piece again and again, so that it is large without taking room.
fn again(name: &str, piece: &[u8], times: usize) -> Entry {
    let chunk = ChunkRef {
        id: ChunkId::of(piece),
        len: u32::try_from(piece.len()).unwrap(),
    };
    Entry {
        kind: EntryKind::File {
            size: (piece.len() * times) as u64,
            chunks: vec![chunk; times],
        },
        ..file(&format!("/home/me/{name}"), &[])
    }
}

#[tokio::test]
async fn large_files_are_cut_or_refused() {
    let line = "0123456789abcdé\n".repeat(20_000);
    let picture = [PNG, &vec![0; 4 << 20][PNG.len()..]].concat();
    let files = vec![
        again("log", line.as_bytes(), 200),
        again("picture-large", &picture, 13),
        again("picture-most", &picture, 12),
    ];
    let contents = [line.as_bytes(), &picture];
    let setup = Setup::new("preview-large", files, &contents).await;
    let log = setup.show("log").await;
    assert_eq!(log.status, 200);
    assert_eq!(log.header("hangar-backup-cut"), Some("1"));
    assert!((1 << 20) - 4 < log.bytes.len() && log.bytes.len() <= 1 << 20);
    assert!(log.text.starts_with(&line) && !log.text.contains('\u{fffd}'));
    let large = setup.show("picture-large").await;
    assert_eq!((large.status, large.code()), (413, "too_large"));
    let most = setup.show("picture-most").await;
    assert_eq!((most.status, most.bytes.len()), (200, 48 << 20));
    setup.server.stop().await;
}

#[tokio::test]
async fn damage_is_told_and_not_shown() {
    let test = "preview-damaged";
    let files = vec![file("/home/me/a", &[HTML])];
    let setup = Setup::new(test, files, &[HTML]).await;
    for (path, _) in tree(&common::folder_of(test).join("data/chunks")) {
        let path = common::folder_of(test).join("data/chunks").join(path);
        std::fs::write(path, [1; 60]).unwrap();
    }
    let shown = setup.show("a").await;
    assert_eq!((shown.status, shown.code()), (410, "damaged"));
    assert!(!shown.text.contains("/home/me"));
    setup.server.stop().await;
}

/// A device may cut a file into as many pieces as it likes.
#[tokio::test]
async fn a_file_of_crumbs_is_shown_quickly() {
    let files = vec![again("crumbs", b"a", 19_000)];
    let setup = Setup::new("preview-crumbs", files, &[b"a"]).await;
    let shown = setup.show("crumbs").await;
    assert_eq!(shown.status, 200, "{}", shown.text);
    assert_eq!(shown.bytes, vec![b'a'; 1000]);
    assert_eq!(shown.header("hangar-backup-cut"), Some("1"));
    setup.server.stop().await;
}

/// A small file that unpacks to more than a browser has memory for.
#[tokio::test]
async fn a_picture_with_too_many_pixels_is_not_shown() {
    let png = |width: u32, height: u32| {
        let sides = [width.to_be_bytes(), height.to_be_bytes()].concat();
        [b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR", &sides[..], &[0; 64]].concat()
    };
    let (most, more) = (png(10_000, 10_000), png(10_001, 10_000));
    // The size of a photo stands after what the camera says, here in another chunk.
    let words = [b"\xff\xd8\xff\xe1\xff\xff", &[7; 0xFFFD][..]].concat();
    let frame = b"\xff\xc0\0\x11\x08\xff\xff\xff\xff\x03";
    let small = b"\xff\xc0\0\x11\x08\x0b\xb8\x0f\xa0\x03";
    // The profile for printing, 3 MiB in 48 parts.
    let many = [b"\xff\xe2\xff\xff", &[7; 0xFFFD][..]].concat().repeat(48);
    let files = vec![
        file("/home/me/a", &[&most]),
        file("/home/me/b", &[&more]),
        file("/home/me/c", &[&words, frame]),
        // Without a size, or one that comes too late.
        file("/home/me/d", &[&words]),
        file("/home/me/e", &[b"\x89PNG\r\n\x1a\nand the rest"]),
        file("/home/me/f", &[&words, &many, &many, &many, small]),
        // As photos are: the size after 40 KiB and after 3 MiB.
        file(
            "/home/me/g",
            &[b"\xff\xd8\xff\xe1\xa0\0", &[7; 0x9FFE], small],
        ),
        file("/home/me/h", &[&words, &many, small]),
    ];
    let contents: [&[u8]; 9] = [
        &most,
        &more,
        &words,
        frame,
        b"\x89PNG\r\n\x1a\nand the rest",
        &many,
        small,
        b"\xff\xd8\xff\xe1\xa0\0",
        &[7; 0x9FFE],
    ];
    let setup = Setup::new("preview-pixels", files, &contents).await;
    for (name, status) in [
        ("a", 200),
        ("b", 413),
        ("c", 413),
        ("d", 413),
        ("e", 413),
        ("f", 413),
        ("g", 200),
        ("h", 200),
    ] {
        let shown = setup.show(name).await;
        assert_eq!(shown.status, status, "{name}");
        if status == 413 {
            assert_eq!(shown.code(), "too_large", "{name}");
        }
    }
    setup.server.stop().await;
}
