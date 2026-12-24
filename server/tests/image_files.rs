//! Partitions, folders, files and ZIPs out of the stored image of a disk, over HTTP. The volume in it
//! is the one of `server/tests/fixtures/ntfs/make.py`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use hangar_backup_disk::testing::{gpt_disk, BASIC};
use hangar_backup_protocol::image::{Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES};
use hangar_backup_protocol::{
    BackupKind, ChunkId, ImageSettings, JobSettings, Method, Retention, RunState, Trigger,
};
use hangar_backup_server::store::NewRun;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::backups::*;
use common::{folder_of, root, Answer, Server};

const BLOCK: usize = IMAGE_BLOCK_BYTES as usize;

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

/// A disk with the volume in its only partition, and the number of a block in which the second half
/// of `sparse.bin` begins, but no list of a folder and no record lies.
fn disk() -> (Vec<u8>, usize) {
    let packed = include_bytes!("fixtures/ntfs/small.img.zst");
    let volume = zstd::decode_all(&packed[..]).unwrap();
    let begin = format!("{:08x} {:08x}", 61, 0);
    let late = volume
        .windows(begin.len())
        .position(|bytes| bytes == begin.as_bytes())
        .unwrap();
    let at = BLOCK - late % BLOCK;
    let (first, sectors) = (at as u64 / 512, volume.len() as u64 / 512);
    let partition = (BASIC, first, first + sectors - 1);
    let mut disk = gpt_disk(first + sectors + 40, &[partition]);
    disk[at..at + volume.len()].copy_from_slice(&volume);
    (disk, (at + late) / BLOCK)
}

fn chunk_files(data: &Path) -> HashSet<PathBuf> {
    let mut files = HashSet::new();
    for folder in std::fs::read_dir(data.join("chunks")).unwrap() {
        let folder = folder.unwrap();
        if folder.file_name() != "tmp" {
            let inside = std::fs::read_dir(folder.path()).unwrap();
            files.extend(inside.map(|file| file.unwrap().path()));
        }
    }
    files
}

struct Setup {
    server: Server,
    cookie: String,
    snapshot: i64,
    /// Where the block with the second half of `sparse.bin` is kept.
    late: PathBuf,
}

impl Setup {
    async fn new(test: &str) -> Self {
        let (image, late) = disk();
        let (mut setup, files) = Self::with(test, &image).await;
        setup.late = files[late].clone();
        setup
    }

    /// A backup of the image, and the file of each block with data.
    async fn with(test: &str, image: &[u8]) -> (Self, Vec<PathBuf>) {
        Self::on(Server::start(test).await, test, image).await
    }

    async fn on(server: Server, test: &str, image: &[u8]) -> (Self, Vec<PathBuf>) {
        let cookie = server.set_up().await;
        let store = &server.app.store;
        let device = add_job(store, 1).await.device;
        sqlx::query("UPDATE devices SET features = 'image' WHERE id = ?")
            .bind(device)
            .execute(&store.pool())
            .await
            .unwrap();
        let settings = JobSettings {
            name: "Disk".into(),
            enabled: true,
            method: Method::Incremental,
            paths: Vec::new(),
            excludes: Vec::new(),
            schedules: Vec::new(),
            retention: Retention {
                keep_last: None,
                keep_days: None,
            },
            image: Some(ImageSettings {
                source: "/dev/sdb".into(),
                disk: None,
            }),
            hooks: None,
            on_connect: None,
        };
        let job = server.app.jobs.create(device, settings).await.unwrap().id;
        let run = NewRun {
            device,
            job,
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
        };
        let run = start(store, run).await;
        let data = folder_of(test).join("data");
        let (mut blocks, mut files) = (Vec::new(), Vec::new());
        for bytes in image.chunks(BLOCK) {
            let block = Block::of(bytes);
            let before = chunk_files(&data);
            if let Block::Chunk(id) = block {
                store.put_chunk(run, id, bytes.to_vec()).await.unwrap();
            }
            let new = chunk_files(&data).difference(&before).next().cloned();
            files.push(new.unwrap_or_default());
            blocks.push(block);
        }
        let page = ImagePage {
            page: 0,
            parts: vec![ImagePart {
                len: image.len() as u64,
                sector: None,
            }],
            first: 0,
            blocks,
        };
        store.put_image_page(run, page).await.unwrap();
        let ended = end(RunState::Succeeded, 1);
        store.finish_run(run, ended).await.unwrap();
        let setup = Self {
            server,
            cookie,
            snapshot: run.run,
            late: PathBuf::new(),
        };
        (setup, files)
    }

    async fn get(&self, route: &str) -> Answer {
        let path = format!("/snapshots/{}/image/{route}", self.snapshot);
        self.server
            .web("GET", &path, &self.cookie, Value::Null)
            .await
    }

    async fn refused(&self, route: &str, status: u16, code: &str) {
        let answer = self.get(route).await;
        assert_eq!((answer.status, answer.code()), (status, code), "{route}");
    }
}

/// For a query.
fn escaped(path: &str) -> String {
    path.bytes().map(|byte| format!("%{byte:02X}")).collect()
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
    while app.image_files.downloads.available_permits() < 4
        || app.zip_downloads.available_permits() < 2
    {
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
