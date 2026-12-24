//! A folder as a ZIP, read by a foreign program: contents, names and times are those of the backup,
//! and what cannot be there is named.

use std::io::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use hangar_backup_protocol::{ChunkId, ChunkRef, Entry, EntryKind, RunState};
use hangar_backup_server::person::Person;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::backups::*;
use common::{folder_of, Answer, Server};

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
    if len(sys.argv) > 2:
        archive.extractall(sys.argv[2])
json.dump(told, sys.stdout)
"#;

fn read(archive: &Path, unpack: Option<&Path>) -> Vec<Value> {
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
    if let Some(folder) = unpack {
        python.arg(folder);
    }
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

struct Setup {
    server: Server,
    cookie: String,
    snapshot: i64,
}

impl Setup {
    async fn new(test: &str, pages: Vec<Vec<Entry>>, contents: &[&[u8]]) -> Self {
        Self::on(Server::start(test).await, pages, contents).await
    }

    async fn on(server: Server, pages: Vec<Vec<Entry>>, contents: &[&[u8]]) -> Self {
        let cookie = server.set_up().await;
        let store = &server.app.store;
        let run = start(store, add_job(store, 1).await).await;
        for content in contents {
            put(store, run, content).await.unwrap();
        }
        let count = u32::try_from(pages.len()).unwrap();
        for (number, page) in (0..).zip(pages) {
            store.put_page(run, number, page).await.unwrap();
        }
        let end = end(RunState::Succeeded, count);
        store.finish_run(run, end).await.unwrap();
        Self {
            server,
            cookie,
            snapshot: run.run,
        }
    }

    async fn get(&self, query: &str) -> Answer {
        let path = format!("/snapshots/{}/zip{query}", self.snapshot);
        self.server
            .web("GET", &path, &self.cookie, Value::Null)
            .await
    }

    /// Saves the whole archive.
    async fn save(&self, test: &str, query: &str) -> std::path::PathBuf {
        let answer = self.get(query).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        let (bytes, whole) = joined(&answer);
        assert!(whole);
        let path = folder_of(test).join("got.zip");
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

fn sha256(bytes: &[u8]) -> String {
    ChunkId::of(bytes).to_string()
}

/// 2024-02-29 23:30:15.5 UTC.
const LEAP_DAY: i64 = 1_709_249_415_500_000_000;

fn at(path: &str, contents: &[&[u8]], modified_ns: i64) -> Entry {
    Entry {
        modified_ns,
        ..file(path, contents)
    }
}

#[tokio::test]
async fn a_foreign_program_unpacks_what_was_backed_up() {
    let test = "zip";
    let long: Vec<u8> = (0..300_000_u32).map(|index| (index % 251) as u8).collect();
    let (first, second) = long.split_at(170_000);
    let old = at("/home/me/docs/old", &[b"small"], -86_400_000_000_000);
    let docs = vec![
        folder("/home/me/docs"),
        at("/home/me/docs/Größe 日本.txt", &[b"small"], LEAP_DAY),
        at("/home/me/docs/empty", &[], LEAP_DAY),
        folder("/home/me/docs/hollow"),
        at("/home/me/docs/long", &[first, second], LEAP_DAY),
        old,
        file("/home/me/docs2", &[b"small"]),
    ];
    let pages = vec![home(), docs];
    let setup = Setup::new(test, pages, &[b"small", first, second]).await;

    let answer = setup.get("?path=/home/me/docs").await;
    assert_eq!(answer.header("content-type"), Some("application/zip"));
    assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));
    let name = answer.header("content-disposition").unwrap();
    assert_eq!(name, "attachment; filename*=UTF-8''docs.zip");

    let query = "?path=/home/me/docs&offset_minutes=120";
    let archive = setup.save(test, query).await;
    let unpacked = folder_of(test).join("unpacked");
    let told = read(&archive, Some(&unpacked));
    let expected: [(&str, &[u8], i64); 6] = [
        ("docs/", b"", 1_700_000_000),
        ("docs/Größe 日本.txt", b"small", 1_709_249_415),
        ("docs/empty", b"", 1_709_249_415),
        ("docs/hollow/", b"", 1_700_000_000),
        ("docs/long", &long, 1_709_249_415),
        ("docs/old", b"small", -86_400),
    ];
    assert_eq!(told.len(), expected.len());
    for (told, (name, content, time)) in told.iter().zip(expected) {
        assert_eq!(told["name"], name);
        assert_eq!(told["size"], content.len());
        assert_eq!(told["sha256"], sha256(content), "{name}");
        assert_eq!(told["utc"], time, "{name}");
    }
    assert_eq!(told[1]["local"], json!([2024, 3, 1, 1, 30, 14]));
    assert_eq!(told[5]["local"], json!([1980, 1, 1, 0, 0, 0]));
    assert_eq!(told[1]["mode"], 0o100_640);
    let files = tree(&unpacked);
    assert_eq!(files.len(), 4);
    assert_eq!(files["docs/long"], long);
    assert!(unpacked.join("docs/hollow").is_dir());

    // Everything, from the root.
    let told = read(&setup.save(test, "").await, None);
    let names: Vec<_> = told
        .iter()
        .map(|told| told["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[..3], ["home/", "home/me/", "home/me/docs/"]);
    assert_eq!(names.last(), Some(&"home/me/docs2"));
    let name = setup.get("").await;
    let name = name.header("content-disposition").unwrap().to_owned();
    assert!(name.ends_with(&format!("backup-{}.zip", setup.snapshot)));

    for (query, status) in [
        ("?path=/home/me/docs/long", 404),
        ("?path=/nowhere", 404),
        ("?offset_minutes=x", 400),
    ] {
        assert_eq!(setup.get(query).await.status, status, "{query}");
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn no_name_leads_out_and_what_is_missing_is_named() {
    let test = "zip-names";
    let link = Entry {
        kind: EntryKind::Symlink {
            target: "/etc".into(),
            folder: true,
        },
        ..file("/home/me/link", &[])
    };
    let mut entries = vec![
        file(r"/home/me/..\..\evil.txt", &[b"x"]),
        file("/home/me/NUL", &[b"x"]),
        file("/home/me/a:b.txt", &[b"x"]),
        file("/home/me/a?b.txt", &[b"x"]),
        file("/home/me/line\nbreak", &[b"x"]),
        link,
        file("/home/me/plain.txt", &[b"x"]),
    ];
    entries.sort_by(|a, b| hangar_backup_protocol::compare_paths(&a.path, &b.path));
    let setup = Setup::new(test, vec![[home(), entries].concat()], &[b"x"]).await;
    let archive = setup.save(test, "?path=/home/me").await;
    let unpacked = folder_of(test).join("unpacked");
    let told = read(&archive, Some(&unpacked));
    assert_eq!(told.len(), 8);
    let mut names = std::collections::HashSet::new();
    for told in &told {
        let name = told["name"].as_str().unwrap();
        assert!(!name.contains(['\\', ':', '?', '\n']), "{name}");
        assert!(name.split('/').all(|part| part != "..") && names.insert(name));
    }
    let files = tree(&unpacked);
    assert_eq!(files.len(), 7, "none on top of another");
    assert_eq!(files["me/plain.txt"], b"x");
    let notes = String::from_utf8(files["hangar-backup-notes.txt"].clone()).unwrap();
    assert!(notes.contains("Left out, a link: /home/me/link\r\n"));
    assert!(notes.contains("Renamed: /home/me/NUL -> me/_NUL~"));
    assert!(notes.contains("Renamed: /home/me/line break -> "));
    assert!(!notes.contains("plain.txt"));
    setup.server.stop().await;
}

#[tokio::test]
async fn damage_and_a_deleted_backup_break_the_download_off() {
    let test = "zip-damaged";
    let contents: Vec<Vec<u8>> = (0..4_u8)
        .map(|seed| {
            let mut state = u32::from(seed) + 1;
            let next = |_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            };
            (0..200_000).map(next).collect()
        })
        .collect();
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let files = (0..4).map(|index| file(&format!("/home/me/{index}"), &[contents[index]]));
    let pages = vec![[home(), files.collect()].concat()];
    let setup = Setup::new(test, pages, &contents).await;
    let chunks = folder_of(test).join("data/chunks");
    // The files are told apart by what opens: the third one is damaged.
    let store = &setup.server.app.store;
    for path in tree(&chunks).keys() {
        let path = chunks.join(path);
        let sound = std::fs::read(&path).unwrap();
        std::fs::write(&path, vec![0x5a; sound.len()]).unwrap();
        if store.chunk(ChunkId::of(contents[2])).await.is_err() {
            break;
        }
        std::fs::write(&path, sound).unwrap();
    }
    let answer = setup.get("").await;
    assert_eq!(answer.status, 200);
    let (bytes, whole) = joined(&answer);
    assert!(!whole, "it looks like a whole archive");
    assert!(bytes.len() < 600_000);

    for page in tree(&folder_of(test).join("data/pages")).keys() {
        let page = folder_of(test).join("data/pages").join(page);
        std::fs::write(page, [1; 60]).unwrap();
    }
    let damaged = setup.get("").await;
    assert_eq!((damaged.status, damaged.code()), (410, "damaged"));
    setup
        .server
        .app
        .store
        .delete_snapshot(setup.snapshot)
        .await
        .unwrap();
    assert_eq!(setup.get("").await.status, 404);
    setup.server.stop().await;
}

#[tokio::test]
async fn only_a_few_are_made_at_once() {
    let test = "zip-busy";
    let setup = Setup::new(test, vec![home()], &[]).await;
    let zips = &setup.server.app.zips;
    let held = [1, 2].map(|_| zips.try_take(Person::Admin, 1).unwrap());
    let busy = setup.get("").await;
    assert_eq!((busy.status, busy.code()), (503, "busy"));
    assert!(busy.header("retry-after").is_some());
    drop(held);
    assert_eq!(read(&setup.save(test, "").await, None).len(), 2);
    let begin = std::time::Instant::now();
    while zips.free() < 2 {
        assert!(begin.elapsed() < std::time::Duration::from_secs(5));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn long_lists_are_whole() {
    let test = "zip-many";
    let files = |page: usize| {
        let names = (0..2000).map(|index| format!("/home/me/{page:02}-{index:04}"));
        names.map(|path| file(&path, &[])).collect()
    };
    let pages = std::iter::once(home()).chain((0..33).map(files)).collect();
    let setup = Setup::new(test, pages, &[]).await;
    let told = read(&setup.save(test, "").await, None);
    assert_eq!(told.len(), 66_002);
    assert_eq!(told[66_001]["name"], "home/me/32-1999");
    setup.server.stop().await;
}

/// `cargo test -p hangar-backup-server --release --test zip -- --ignored`: needs 5 GB of space.
#[tokio::test]
#[ignore = "writes 5 GB"]
async fn files_above_four_gigabytes_are_whole() {
    let test = "zip-large";
    let piece = vec![0xa5; 4 << 20];
    let times = 1100;
    let chunk = ChunkRef {
        id: ChunkId::of(&piece),
        len: 4 << 20,
    };
    let large = Entry {
        kind: EntryKind::File {
            size: u64::from(chunk.len) * times as u64,
            chunks: vec![chunk; times],
        },
        ..file("/home/me/a", &[])
    };
    let entries = [home(), vec![large, file("/home/me/b", &[b"small"])]].concat();
    let setup = Setup::new(test, vec![entries], &[&piece, b"small"]).await;
    let archive = folder_of(test).join("got.zip");
    let answer = setup.get("").await;
    let (bytes, whole) = joined(&answer);
    assert!(whole);
    let mut saved = std::fs::File::create(&archive).unwrap();
    saved.write_all(&bytes).unwrap();
    drop((saved, bytes, answer));
    let told = read(&archive, None);
    std::fs::remove_file(&archive).unwrap();
    assert_eq!(told.len(), 4);
    assert_eq!(told[2]["size"], (4_u64 << 20) * times as u64);
    assert_eq!(told[3]["sha256"], sha256(b"small"));
    setup.server.stop().await;
}

#[tokio::test]
async fn names_that_differ_only_in_case_are_spoken_of() {
    let test = "zip-case";
    let twins = vec![
        file("/home/me/A.txt", &[b"x"]),
        file("/home/me/a.txt", &[b"x"]),
        folder("/home/me/b"),
        file("/home/me/b/c", &[b"x"]),
        folder("/home/me/d"),
        file("/home/me/d/C", &[b"x"]),
    ];
    let setup = Setup::new(test, vec![home(), twins], &[b"x"]).await;
    for (query, spoken) in [("", true), ("?path=/home/me/b", false)] {
        let archive = setup.save(test, query).await;
        let names: Vec<_> = read(&archive, None)
            .iter()
            .map(|item| item["name"].as_str().unwrap().to_owned())
            .collect();
        let told = names.iter().any(|name| name == "hangar-backup-notes.txt");
        assert_eq!(told, spoken, "{query}: {names:?}");
    }
    setup.server.stop().await;
}

/// Two browsers that stand still must not keep everybody else from a ZIP: the limit of the connection
/// for answers holds here too.
#[tokio::test]
async fn a_download_nobody_takes_gives_its_place_back() {
    let root = common::root("zip-stalled");
    let patience = Duration::from_secs(2);
    let server = Server::start_fully(&root, false, None, Duration::ZERO, |app| {
        app.paces.patience = patience;
    })
    .await;
    // Far more than the buffers on the way hold.
    let piece = vec![7; 1024 * 1024];
    let large = file("/home/me/large", &vec![&piece[..]; 96]);
    let small = vec![
        folder("/home/me/small"),
        file("/home/me/small/a", &[b"small"]),
    ];
    let pages = vec![home(), vec![large], small];
    let setup = Setup::on(server, pages, &[&piece, b"small"]).await;
    let stand_still = async |path: &str| {
        let mut stream = TcpStream::connect(setup.server.address).await.unwrap();
        let request = format!(
            "GET /api/v1/snapshots/{}/{path} HTTP/1.1\r\nHost: x\r\nx-hangar-backup: 1\r\n\
             Cookie: {}\r\n\r\n",
            setup.snapshot, setup.cookie
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut head = [0; 12];
        stream.read_exact(&mut head).await.unwrap();
        assert_eq!(&head, b"HTTP/1.1 200");
        stream
    };
    let begin = Instant::now();
    let _zips = [stand_still("zip").await, stand_still("zip").await];
    let mut single = stand_still("file?path=/home/me/large").await;
    let single_began = Instant::now();
    let small = "?path=/home/me/small";
    assert_eq!(setup.get(small).await.status, 503);
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if setup.get(small).await.status == 200 {
            break;
        }
        assert!(begin.elapsed() < Duration::from_secs(20), "still taken");
    }
    // It began after the ZIPs, so its own patience ends later than theirs. Reading before that would
    // only set it going again.
    tokio::time::sleep((patience * 3).saturating_sub(single_began.elapsed())).await;
    let mut rest = Vec::new();
    let _ = single.read_to_end(&mut rest).await;
    assert!(
        rest.len() < 96 * 1024 * 1024,
        "everything arrived after all"
    );
    setup.server.stop().await;
}

/// HEAD says what GET would, for a file as for a ZIP, and takes no place.
#[tokio::test]
async fn head_tells_what_a_download_would_say() {
    let test = "zip-head";
    let long = [b"some ".as_slice(), b"content"];
    let files = vec![
        file("/home/me/Größe.txt", &long),
        file("/home/me/empty", &[]),
    ];
    let pages = vec![[home(), files].concat()];
    let setup = Setup::new(test, pages, &long).await;
    let app = &setup.server.app;
    let ask = async |method: &str, route: &str| {
        let path = format!("/snapshots/{}/{route}", setup.snapshot);
        let cookie = &setup.cookie;
        setup.server.web(method, &path, cookie, Value::Null).await
    };
    let both = async |route: &str| {
        let (head, get) = (ask("HEAD", route).await, ask("GET", route).await);
        assert!(head.bytes.is_empty(), "{route}");
        assert_eq!(head.status, get.status, "{route}");
        let code = (get.status != 200).then(|| get.code());
        assert_eq!(head.header("x-error-code"), code, "{route}");
        for name in [
            "content-type",
            "content-length",
            "content-disposition",
            "content-security-policy",
            "x-content-type-options",
            "retry-after",
        ] {
            assert_eq!(head.header(name), get.header(name), "{route} {name}");
        }
        get.status
    };
    let sound = "file?path=/home/me/Gr%C3%B6%C3%9Fe.txt";
    for (route, status) in [
        (sound, 200),
        ("file?path=/home/me/empty", 200),
        ("file?path=/home/me/none", 404),
        ("file?path=/home/me", 404),
        ("file", 400),
        ("zip", 200),
        ("zip?path=/home/me", 200),
        ("zip?path=/none", 404),
    ] {
        assert_eq!(both(route).await, status, "{route}");
    }
    let count = async || {
        let sum = "SELECT count(*) * 1000000 + coalesce(sum(count), 0) FROM activity";
        let rows = sqlx::query_scalar::<_, i64>(sum);
        rows.fetch_one(&app.store.pool()).await.unwrap()
    };
    let before = count().await;
    let one = app.zips.try_take(Person::Admin, 1).unwrap();
    for route in ["zip", sound, "zip"] {
        assert_eq!(ask("HEAD", route).await.status, 200);
    }
    let other = app.zips.try_take(Person::Admin, 1).unwrap();
    assert_eq!(count().await, before, "nothing was downloaded");
    assert_eq!(both("zip").await, 503);
    drop((one, other));

    for path in tree(&folder_of(test).join("data/chunks")).keys() {
        let path = folder_of(test).join("data/chunks").join(path);
        std::fs::write(path, [1; 60]).unwrap();
    }
    assert_eq!(both(sound).await, 410);
    setup.server.stop().await;
}
