//! Partitions, folders, files and ZIPs out of the stored image of a disk, over HTTP. The volume in it
//! is the one of `server/tests/fixtures/ntfs/make.py`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use hangar_backup_protocol::ChunkId;
use hangar_backup_server::person::Person;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::backups::*;
use common::images::{crowd, disk, escaped, list_of_unknown, records, Named, Setup, BLOCK};
use common::{folder_of, root, Answer, Server};

/// Opens the archive with Python, which checks every check value, unpacks it and tells what is
/// there.
const READER: &str = r#"
import hashlib, json, os, struct, sys, zipfile
told = []
with zipfile.ZipFile(sys.argv[1]) as archive:
    for item in archive.infolist():
        stamp, extra = None, item.extra
        while len(extra) >= 4:
            kind, size = struct.unpack("<HH", extra[:4])
            if kind == 0x5455:
                stamp = struct.unpack("<i", extra[5:9])[0]
            extra = extra[4 + size:]
        digest = hashlib.sha256()
        with archive.open(item) as content:
            while piece := content.read(1 << 20):
                digest.update(piece)
        told.append({
            "name": item.filename, "size": item.file_size, "sha256": digest.hexdigest(),
            "local": list(item.date_time), "utc": stamp, "mode": item.external_attr >> 16,
        })
json.dump(told, sys.stdout)
"#;

fn read(archive: &Path) -> Vec<Value> {
    let script = archive.with_extension("py");
    std::fs::write(&script, READER).unwrap();
    let mut python = match cfg!(windows) {
        true => {
            let mut python = Command::new("py");
            python.arg("-3");
            python
        }
        false => Command::new("python3"),
    };
    python.args(["-I", "-X", "utf8"]).arg(script).arg(archive);
    let told = python.output().expect("Python 3 reads the archive");
    assert!(
        told.status.success(),
        "{}",
        String::from_utf8_lossy(&told.stderr)
    );
    serde_json::from_slice(&told.stdout).unwrap()
}

/// The body without the lengths HTTP puts in, and whether its end came.
fn joined(answer: &Answer) -> (Vec<u8>, bool) {
    assert_eq!(answer.header("transfer-encoding"), Some("chunked"));
    assert_eq!(answer.header("content-length"), None);
    let (mut rest, mut body) = (&answer.bytes[..], Vec::new());
    while let Some(end) = rest.windows(2).position(|pair| pair == b"\r\n") {
        let len = std::str::from_utf8(&rest[..end]).unwrap();
        let len = usize::from_str_radix(len, 16).unwrap();
        if len == 0 {
            return (body, true);
        }
        let begin = end + 2;
        let Some(piece) = rest.get(begin..begin + len) else {
            break;
        };
        body.extend(piece);
        rest = rest.get(begin + len + 2..).unwrap_or_default();
    }
    (body, false)
}

/// Kind, size, time in units of 100 ns since 1970 and SHA-256 by path.
type List = BTreeMap<&'static str, (&'static str, u64, i64, &'static str)>;

fn list() -> List {
    let lines = include_str!("fixtures/ntfs/small.txt").lines();
    let line = |line: &'static str| {
        let parts: Vec<_> = line.split('\t').collect();
        let [kind, bytes, modified, sha256, path] = parts[..] else {
            panic!("{line}");
        };
        let of = (
            kind,
            bytes.parse().unwrap(),
            modified.parse().unwrap(),
            sha256,
        );
        (path, of)
    };
    lines.map(line).collect()
}

/// The image holds what only the system may read, so the files of its computer are all a member gets.
#[tokio::test]
async fn a_member_opens_and_restores_no_image() {
    let setup = Setup::new("image-member").await;
    let (server, admin) = (&setup.server, &setup.cookie);
    let devices = server.get("/devices", admin).await.body;
    let device = devices[0]["id"].as_i64().unwrap();
    let (_, anna) = server.member(admin, "Anna", &[device]).await;
    let base = format!("/snapshots/{}", setup.snapshot);
    for path in [
        "image/partitions",
        "image/entries?partition=1",
        "image/file?partition=1&path=/a.txt",
        "image/zip?partition=1",
        "entries",
        "entries?path=/",
        "file?path=/",
        "preview?path=/",
        "zip",
        "search?q=a",
    ] {
        let answer = server.get(&format!("{base}/{path}"), &anna).await;
        assert!(
            answer.status >= 400,
            "{path}: {} {}",
            answer.status,
            answer.text
        );
    }
    let target = json!({ "device_id": device, "target": "/dev/sdb" });
    let restore = format!("{base}/restore-image");
    assert_eq!(server.post(&restore, &anna, target).await.status, 403);
    setup.server.stop().await;
}

#[tokio::test]
async fn folders_and_files_come_out_of_the_image_of_a_disk() {
    let setup = Setup::new("image-files").await;
    let answer = setup.get("partitions").await;
    assert_eq!(answer.status, 200, "{}", answer.text);
    let expected = json!({ "partitions": [{
        "number": 1, "bytes": 4 << 20, "file_system": "NTFS", "label": "Test Ä", "readable": true,
    }]});
    assert_eq!(answer.body, expected);

    let root = setup.get("entries?partition=1").await;
    assert_eq!(root.status, 200, "{}", root.text);
    assert_eq!(root.body["entries"][0]["name"], "Folder");
    assert_eq!(root.body["entries"][0]["kind"], "folder");
    assert_eq!(root.body["next"], Value::Null);
    let list = list();
    for (path, (kind, bytes, modified, sha256)) in &list {
        let query = format!("file?partition=1&path={}", escaped(path));
        let answer = setup.get(&query).await;
        if *kind != "file" {
            let expected = match *kind {
                "folder" => (404, "not_found"),
                "link" => (409, "image_link"),
                "compressed" => (409, "image_compressed"),
                _ => (409, "image_unsupported"),
            };
            assert_eq!((answer.status, answer.code()), expected, "{path}");
            continue;
        }
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(answer.header("content-length"), Some(&*bytes.to_string()));
        assert_eq!(ChunkId::of(&answer.bytes).to_string(), *sha256, "{path}");
        assert!(*modified > 0);
    }
    let path = escaped("/Folder/Größe und Maß.txt");
    let answer = setup.get(&format!("file?partition=1&path={path}")).await;
    let expected = [
        ("content-type", "application/octet-stream"),
        ("x-content-type-options", "nosniff"),
        (
            "content-disposition",
            "attachment; filename*=UTF-8''Gr%C3%B6%C3%9Fe%20und%20Ma%C3%9F.txt",
        ),
    ];
    for (name, value) in expected {
        assert_eq!(answer.header(name), Some(value));
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn what_is_not_there_or_not_asked_right_says_so() {
    let setup = Setup::new("image-files-refused").await;
    for (route, status, code) in [
        ("entries?partition=2", 404, "not_found"),
        ("entries?partition=0", 404, "not_found"),
        ("entries?partition=1&path=/none", 404, "not_found"),
        ("entries?partition=1&path=/streams.txt", 404, "not_found"),
        ("entries?partition=1&path=/junction", 409, "image_link"),
        ("entries?partition=1&cursor=x", 422, "query"),
        ("entries", 400, "bad_request"),
        ("file?partition=1", 400, "bad_request"),
        ("file?partition=1&path=/..", 404, "not_found"),
        ("file?partition=1&path=/$MFT", 404, "not_found"),
        ("zip?partition=1&path=/none", 404, "not_found"),
        ("zip?partition=1&path=/junction", 409, "image_link"),
        ("zip?partition=x", 400, "bad_request"),
    ] {
        setup.refused(route, status, code).await;
    }
    let none = Setup {
        snapshot: setup.snapshot + 1,
        ..setup
    };
    for route in [
        "partitions",
        "entries?partition=1",
        "file?partition=1&path=/a",
        "zip?partition=1",
    ] {
        none.refused(route, 404, "not_found").await;
    }
    // A backup of files has its own ways.
    let store = &none.server.app.store;
    let job = add_job(store, 2).await;
    let files = Setup {
        snapshot: back_up(store, job, &[b"some file"]).await,
        ..none
    };
    for route in [
        "partitions",
        "entries?partition=1",
        "file?partition=1&path=/a",
        "zip?partition=1",
    ] {
        files.refused(route, 409, "not_image").await;
    }
    let path = format!("/snapshots/{}/image/partitions", files.snapshot);
    let answer = files.server.web("GET", &path, "", Value::Null).await;
    assert_eq!(answer.status, 401);
    files.server.stop().await;
}

#[tokio::test]
async fn a_disk_nobody_can_read_has_no_partitions_and_no_error() {
    let noise: Vec<u8> = (0..BLOCK as u32 + 512)
        .map(|at| (at.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let (setup, _) = Setup::with("image-files-noise", &noise).await;
    let answer = setup.get("partitions").await;
    assert_eq!(answer.status, 200, "{}", answer.text);
    let readable = |partition: &Value| partition["readable"] == true;
    let found = answer.body["partitions"].as_array().unwrap();
    assert!(!found.iter().any(readable));
    setup.refused("entries?partition=1", 404, "not_found").await;
    setup.server.stop().await;
}

#[tokio::test]
async fn a_folder_comes_as_a_zip_a_foreign_program_can_read() {
    let test = "image-files-zip";
    let setup = Setup::new(test).await;
    let answer = setup.get("zip?partition=1").await;
    assert_eq!(answer.status, 200, "{}", answer.text);
    assert_eq!(answer.header("content-type"), Some("application/zip"));
    let name = format!("attachment; filename*=UTF-8''backup-{}.zip", setup.snapshot);
    assert_eq!(answer.header("content-disposition"), Some(&*name));
    let (bytes, whole) = joined(&answer);
    assert!(whole);
    let archive = folder_of(test).join("got.zip");
    std::fs::write(&archive, bytes).unwrap();
    let told = read(&archive);
    let found: BTreeMap<&str, &Value> = told
        .iter()
        .map(|item| (item["name"].as_str().unwrap(), item))
        .collect();
    assert_eq!(found.len(), told.len());
    let mut count = 0;
    for (path, (kind, bytes, modified, sha256)) in &list() {
        let name = match *kind {
            "file" => path[1..].to_owned(),
            "folder" => format!("{}/", &path[1..]),
            _ => {
                assert!(!found.contains_key(&path[1..]), "{path}");
                continue;
            }
        };
        let item = found.get(&*name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(item["size"], *bytes, "{path}");
        assert_eq!(item["utc"], modified / 10_000_000, "{path}");
        if *kind == "file" {
            assert_eq!(item["sha256"], *sha256, "{path}");
        }
        count += 1;
    }
    assert_eq!(told.len(), count + 1, "and the notes");

    let unpacked = Command::new(if cfg!(windows) { "py" } else { "python3" })
        .args(["-I", "-X", "utf8", "-c"])
        .arg("import sys, zipfile; print(zipfile.ZipFile(sys.argv[1]).read('hangar-backup-notes.txt').decode())")
        .arg(&archive)
        .output()
        .unwrap();
    let notes = String::from_utf8(unpacked.stdout).unwrap();
    for line in [
        "Left out, a link: /junction",
        "Left out, compressed by Windows: /compact.exe",
        "Left out, compressed by Windows: /packed/compressed.txt",
        "Left out, cannot be read out of an image: /unknown.dat",
        "1 files have further contents (alternate data streams), which are left out.",
    ] {
        assert!(notes.contains(line), "{line}\n{notes}");
    }

    // The chosen folder is the topmost name, as in the ZIP of a backup of files.
    let answer = setup.get("zip?partition=1&path=/Folder/a").await;
    let name = answer.header("content-disposition").unwrap();
    assert_eq!(name, "attachment; filename*=UTF-8''a.zip");
    std::fs::write(&archive, joined(&answer).0).unwrap();
    let told = read(&archive);
    let names: Vec<_> = told
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a/", "a/b/", "a/b/c/", "a/b/c/deep.bin"]);
    setup.server.stop().await;
}

#[tokio::test]
async fn damage_in_the_store_breaks_a_download_off() {
    let setup = Setup::new("image-files-damaged").await;
    let len = std::fs::metadata(&setup.late).unwrap().len() as usize;
    std::fs::write(&setup.late, vec![0x5a; len]).unwrap();

    let answer = setup.get("file?partition=1&path=/sparse.bin").await;
    assert_eq!(answer.status, 200);
    let promised: usize = answer.header("content-length").unwrap().parse().unwrap();
    assert_eq!(promised, 3 << 20);
    // The connection may break before all that was sound is through, never after it.
    assert!(answer.bytes.len() <= 1 << 20, "{}", answer.bytes.len());
    assert!(answer.bytes.is_empty() || answer.text.starts_with("0000003c 00000000"));
    // Where the damage is at the beginning, no download begins.
    setup
        .refused(
            "file?partition=1&path=/unknown.dat",
            409,
            "image_unsupported",
        )
        .await;

    let answer = setup.get("zip?partition=1").await;
    assert_eq!(answer.status, 200);
    let (_, whole) = joined(&answer);
    assert!(!whole);
    // What does not need the damaged block comes whole.
    let answer = setup.get("zip?partition=1&path=/Folder").await;
    assert!(joined(&answer).1);

    // Every place is free again, once the threads are through.
    let app = &setup.server.app;
    let begin = std::time::Instant::now();
    while app.image_files.downloads.available_permits() < 4 || app.zips.free() < 2 {
        assert!(begin.elapsed() < std::time::Duration::from_secs(30));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn damage_at_the_beginning_is_an_error_and_a_full_house_says_when_to_come_back() {
    let test = "image-files-busy";
    let (image, _) = disk();
    let (setup, files) = Setup::with(test, &image).await;
    let downloads = setup.server.app.image_files.downloads.clone();
    let taken = downloads.try_acquire_many_owned(4).unwrap();
    let answer = setup.get("file?partition=1&path=/streams.txt").await;
    assert_eq!((answer.status, answer.code()), (503, "busy"));
    assert_eq!(answer.header("retry-after"), Some("30"));
    drop(taken);

    let len = std::fs::metadata(&files[0]).unwrap().len() as usize;
    std::fs::write(&files[0], vec![0x5a; len]).unwrap();
    for route in [
        "partitions",
        "entries?partition=1",
        "file?partition=1&path=/a",
        "zip?partition=1",
    ] {
        setup.refused(route, 410, "damaged").await;
    }
    setup.server.stop().await;
}

/// HTTP/1.0 could not tell a broken archive from a whole one. A file has its length and still comes.
#[tokio::test]
async fn a_zip_is_refused_over_http_1_0() {
    let test = "image-files-1-0";
    // Without TLS, like behind a proxy.
    let hold = std::time::Duration::from_millis(50);
    let server = Server::start_in(&root(test), false, hold).await;
    let (setup, _) = Setup::on(server, test, &disk().0).await;
    for (route, begin) in [
        ("zip?partition=1", "HTTP/1.0 505 "),
        ("file?partition=1&path=/streams.txt", "HTTP/1.0 200 "),
    ] {
        let request = format!(
            "GET /api/v1/snapshots/{}/image/{route} HTTP/1.0\r\nHost: {}\r\n\
             x-hangar-backup: 1\r\nCookie: {}\r\n\r\n",
            setup.snapshot, setup.server.address, setup.cookie
        );
        let mut stream = TcpStream::connect(setup.server.address).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with(begin), "{answer}");
        assert_eq!(
            answer.contains(r#""code":"http_version""#),
            route.starts_with("zip")
        );
        assert_eq!(answer.ends_with("the content"), route.starts_with("file"));
    }
    setup.server.stop().await;
}

/// How long the way through the store takes. The images are those of the unit test with the same
/// variable.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs images of some GiB in HANGAR_NTFS_IMAGES"]
async fn large_downloads_are_measured() {
    let folder = PathBuf::from(std::env::var("HANGAR_NTFS_IMAGES").expect("the images"));
    for (image, routes) in [
        (
            "many.img",
            [
                "entries?partition=0&path=/many",
                "zip?partition=0&path=/many",
            ],
        ),
        (
            "big.img",
            ["entries?partition=0", "file?partition=0&path=/big.bin"],
        ),
    ] {
        let bytes = std::fs::read(folder.join(image)).unwrap();
        let (setup, _) = Setup::with("image-files-large", &bytes).await;
        for route in routes {
            let begin = std::time::Instant::now();
            let answer = setup.get(route).await;
            assert_eq!(answer.status, 200, "{}", answer.text);
            let took = begin.elapsed();
            println!("{image} {route}: {} bytes in {took:?}", answer.bytes.len());
            if route.starts_with("zip") {
                assert!(joined(&answer).1);
            } else if route.starts_with("file") {
                assert_eq!(answer.bytes.len(), 1 << 30);
            }
        }
        setup.server.stop().await;
    }
}

/// A crowd of names with nothing to send for any of them: each stands for a file with the longest
/// list of attributes there may be, of kinds nobody knows.
fn slow(count: usize) -> Vec<u8> {
    let mut image = list_of_unknown(8192, 1);
    let names = (0..count).map(|at| Named {
        name: format!("{at:08}"),
        space: 1,
        record: 0,
    });
    crowd(&mut image, 1, names);
    image
}

const SLOW: &str = "/many/file%20number%20000149.txt";

#[tokio::test(flavor = "multi_thread")]
async fn a_list_of_attributes_that_never_ends_is_left_out() {
    // 30 times 8 MiB. Windows ends at 256 KiB.
    let image = list_of_unknown(256 * 1024, 30);
    let (setup, _) = Setup::with("image-files-endless", &image).await;
    let begin = Instant::now();
    let path = escaped("/many/file number 000000.txt");
    setup
        .refused(
            &format!("file?partition=0&path={path}"),
            409,
            "image_damaged",
        )
        .await;
    let notes = notes_of(&setup, "image-files-endless", "/many").await;
    assert!(begin.elapsed() < Duration::from_secs(20));
    let line = "Left out, damaged in the image: /many/file number 000000.txt";
    assert!(notes.contains(line), "{notes}");
    setup.server.stop().await;
}

/// The text beside the files of a ZIP.
async fn notes_of(setup: &Setup, test: &str, path: &str) -> String {
    let answer = setup.get(&format!("zip?partition=0&path={path}")).await;
    assert_eq!(answer.status, 200, "{}", answer.text);
    let (bytes, whole) = joined(&answer);
    assert!(whole);
    let archive = folder_of(test).join("notes.zip");
    std::fs::write(&archive, bytes).unwrap();
    assert!(read(&archive).len() > 1);
    let python = Command::new(if cfg!(windows) { "py" } else { "python3" })
        .args(["-I", "-X", "utf8", "-c"])
        .arg("import sys, zipfile; print(zipfile.ZipFile(sys.argv[1]).read('hangar-backup-notes.txt').decode())")
        .arg(&archive)
        .output()
        .unwrap();
    String::from_utf8(python.stdout).unwrap()
}

/// What ends a ZIP that has nothing to send for a long time.
enum Ending {
    ClientLeaves,
    SignOut,
    ServerStops,
}

/// How long it takes from there until its thread is through.
async fn ends(test: &str, how: Ending) -> Duration {
    let server = Server::start_changed(test, |app| {
        app.image_files.check_every = Duration::from_millis(200);
    })
    .await;
    // Takes minutes when nothing ends it.
    let (setup, _) = Setup::on(server, test, &slow(20_000)).await;
    let route = format!(
        "/snapshots/{}/image/zip?partition=0&path={SLOW}",
        setup.snapshot
    );
    let app = setup.server.app.clone();
    let begin = {
        let request = setup.server.web("GET", &route, &setup.cookie, Value::Null);
        tokio::pin!(request);
        let early = tokio::time::timeout(Duration::from_secs(3), &mut request).await;
        assert!(early.is_err(), "it is not slow enough to see anything");
        assert_eq!(app.zips.free(), 1);
        match how {
            Ending::ClientLeaves => Instant::now(),
            Ending::SignOut => {
                let out = setup
                    .server
                    .web("POST", "/logout", &setup.cookie, Value::Null);
                assert_eq!(out.await.status, 204);
                let begin = Instant::now();
                let answer = tokio::time::timeout(Duration::from_secs(30), request).await;
                assert!(!joined(&answer.expect("it goes on without a session")).1);
                begin
            }
            Ending::ServerStops => {
                app.stopping.send_replace(true);
                let begin = Instant::now();
                let answer = tokio::time::timeout(Duration::from_secs(30), request).await;
                assert!(!joined(&answer.expect("it goes on while the server stops")).1);
                begin
            }
        }
    };
    while app.zips.free() < 2 {
        assert!(begin.elapsed() < Duration::from_secs(30), "it goes on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let took = begin.elapsed();
    drop(app);
    setup.server.stop().await;
    took
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_with_nothing_to_send_ends_when_the_browser_goes() {
    let took = ends("image-files-gone", Ending::ClientLeaves).await;
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_with_nothing_to_send_ends_with_the_session() {
    let took = ends("image-files-signed-out", Ending::SignOut).await;
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_with_nothing_to_send_ends_with_the_server() {
    let took = ends("image-files-stopping", Ending::ServerStops).await;
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_takes_too_long_is_left_out_of_a_zip_and_named() {
    let test = "image-files-patience";
    let server = Server::start_changed(test, |app| {
        app.image_files.patience = Duration::ZERO;
    })
    .await;
    let (setup, _) = Setup::on(server, test, &slow(3)).await;
    let answer = setup.get(&format!("zip?partition=0&path={SLOW}")).await;
    let (bytes, whole) = joined(&answer);
    assert!(whole);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("file number 000149.txt/"));
    let notes = notes_of(&setup, test, SLOW).await;
    for name in 0..3 {
        let line = format!(
            "takes too long to read out of an image: /many/file number 000149.txt/{name:08}"
        );
        assert!(notes.contains(&line), "{notes}");
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn names_no_system_makes_come_apart_and_are_told() {
    let test = "image-files-names";
    let mut image = list_of_unknown(16, 1);
    assert!(records(&image).len() > 10);
    let names = [
        ("twice.txt", 1, 1),
        ("twice.txt", 1, 2),
        ("photo\u{202E}gpj.exe", 1, 3),
        ("Hangar-Backup-Notes.TXT", 1, 4),
        ("A long name.txt", 1, 5),
        ("ALONGN~1.TXT", 2, 5),
        ("ALONE~1.TXT", 2, 6),
    ];
    let names = names.map(|(name, space, record)| Named {
        name: name.to_owned(),
        space,
        record,
    });
    crowd(&mut image, 1, names.into_iter());
    let (setup, _) = Setup::with(test, &image).await;
    let notes = notes_of(&setup, test, SLOW).await;
    let folder = "/many/file number 000149.txt";
    for line in [
        format!("Left out, the folder has this name twice: {folder}/twice.txt"),
        format!("Renamed: {folder}/photo gpj.exe -> file number 000149.txt/photo_gpj~"),
        format!("Renamed: {folder}/Hangar-Backup-Notes.TXT -> "),
        "1 entries that only the file system shows".to_owned(),
    ] {
        assert!(notes.contains(&line), "{line}\n{notes}");
    }
    let told = read(&folder_of(test).join("notes.zip"));
    let mut names: Vec<_> = told.iter().map(|it| it["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 6, "{names:?}");
    names.sort_unstable();
    names.dedup_by_key(|name| name.to_lowercase());
    assert_eq!(names.len(), 6);
    setup.server.stop().await;
}

/// HEAD says what GET would and leaves nothing behind.
#[tokio::test]
async fn head_tells_what_a_download_would_say() {
    let setup = Setup::new("image-files-head").await;
    let app = setup.server.app.clone();
    let head = async |route: &str| {
        let path = format!("/snapshots/{}/image/{route}", setup.snapshot);
        setup
            .server
            .web("HEAD", &path, &setup.cookie, Value::Null)
            .await
    };
    for route in [
        "file?partition=1&path=/streams.txt",
        "file?partition=1&path=/sparse.bin",
        "file?partition=1&path=/none",
        "file?partition=1&path=/junction",
        "file?partition=1&path=/compact.exe",
        "file?partition=1&path=/Folder",
        "file?partition=1",
        "file?partition=2&path=/a",
        "zip?partition=1",
        "zip?partition=1&path=/Folder/a",
        "zip?partition=1&path=/junction",
        "zip?partition=1&path=/none",
        "zip?partition=x",
    ] {
        same(&head(route).await, &setup.get(route).await, route);
    }
    let count = async || {
        let rows = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) * 1000000 + coalesce(sum(count), 0) FROM activity",
        );
        rows.fetch_one(&app.store.pool()).await.unwrap()
    };
    let before = count().await;
    let files = app.image_files.downloads.clone();
    let zips = &app.zips;
    // No place is taken: with one left many may ask at once.
    let taken = (
        files.clone().try_acquire_many_owned(3),
        zips.try_take(Person::Admin, 1),
    );
    let (file, zip) = ("file?partition=1&path=/streams.txt", "zip?partition=1");
    let all = tokio::join!(
        head(file),
        head(zip),
        head(file),
        head(zip),
        head(file),
        head(zip)
    );
    for answer in [all.0, all.1, all.2, all.3, all.4, all.5] {
        assert_eq!(answer.status, 200);
        assert!(answer.bytes.is_empty());
    }
    let rest = (files.try_acquire_owned(), zips.try_take(Person::Admin, 1));
    assert!(rest.0.is_ok() && rest.1.is_some());
    for route in [file, zip] {
        let answer = head(route).await;
        assert_eq!(
            (answer.status, answer.header("x-error-code")),
            (503, Some("busy"))
        );
        assert_eq!(answer.header("retry-after"), Some("30"));
    }
    drop((taken, rest));
    assert_eq!(count().await, before);
    drop(app);
    setup.server.stop().await;
}

fn same(head: &Answer, get: &Answer, route: &str) {
    assert!(head.bytes.is_empty(), "{route}");
    assert_eq!(head.status, get.status, "{route}");
    if get.status != 200 {
        assert_eq!(head.header("x-error-code"), Some(get.code()), "{route}");
    }
    for name in [
        "content-type",
        "content-length",
        "content-disposition",
        "content-security-policy",
        "x-content-type-options",
        "x-error-code",
        "retry-after",
    ] {
        assert_eq!(head.header(name), get.header(name), "{route} {name}");
    }
}
