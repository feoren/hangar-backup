//! Against a volume made by ntfs-3g (`server/tests/fixtures/ntfs/make.py`): every name, time and byte
//! of its list, and thousands of damaged copies.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use hangar_backup_disk::testing::{gpt_disk, BASIC, MSR};
use hangar_backup_protocol::image::IMAGE_BLOCK_BYTES;
use sha2::{Digest as _, Sha256};

use super::blocks::Blocks;
use super::*;

const BLOCK: usize = IMAGE_BLOCK_BYTES as usize;

/// The volume with some bytes changed.
struct Memory {
    bytes: Arc<Vec<u8>>,
    changes: Vec<(usize, Vec<u8>)>,
}

impl Blocks for Memory {
    fn bytes(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn block(&mut self, number: u64) -> Result<Option<Vec<u8>>, StoreError> {
        let from = number as usize * BLOCK;
        let to = self.bytes.len().min(from + BLOCK);
        let mut block = self.bytes[from..to].to_vec();
        for (at, change) in &self.changes {
            for (at, byte) in (*at..).zip(change) {
                if (from..to).contains(&at) {
                    block[at - from] = *byte;
                }
            }
        }
        Ok(Some(block))
    }
}

struct OnDisk(File, u64);

impl Blocks for OnDisk {
    fn bytes(&self) -> u64 {
        self.1
    }

    fn block(&mut self, number: u64) -> Result<Option<Vec<u8>>, StoreError> {
        let from = number * BLOCK as u64;
        let mut block = vec![0; (self.1 - from).min(BLOCK as u64) as usize];
        self.0.seek(SeekFrom::Start(from)).unwrap();
        self.0.read_exact(&mut block).unwrap();
        Ok(Some(block))
    }
}

fn small() -> Arc<Vec<u8>> {
    static BYTES: OnceLock<Arc<Vec<u8>>> = OnceLock::new();
    let packed = include_bytes!("../../tests/fixtures/ntfs/small.img.zst");
    BYTES
        .get_or_init(|| Arc::new(zstd::decode_all(&packed[..]).unwrap()))
        .clone()
}

const SMALL_LIST: &str = include_str!("../../tests/fixtures/ntfs/small.txt");

fn disk(bytes: Arc<Vec<u8>>, changes: Vec<(usize, Vec<u8>)>) -> Disk {
    Disk::new(Box::new(Memory { bytes, changes }), None)
}

fn open(changes: Vec<(usize, Vec<u8>)>) -> Files {
    Files::open(disk(small(), changes), WHOLE).unwrap()
}

#[derive(Debug, PartialEq, Eq)]
struct Line {
    kind: &'static str,
    bytes: u64,
    /// In units of 100 ns since 1970.
    modified: i128,
    sha256: String,
}

fn listed(text: &'static str) -> BTreeMap<String, Line> {
    let lines = text.lines().map(|line| {
        let [kind, bytes, modified, sha256, path] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let line = Line {
            kind,
            bytes: bytes.parse().unwrap(),
            modified: modified.parse().unwrap(),
            sha256: sha256.to_owned(),
        };
        (path.to_owned(), line)
    });
    lines.collect()
}

/// Everything in a volume, the way a ZIP goes through it.
fn walk(files: &mut Files, most: u64) -> Result<BTreeMap<String, Line>, ImageFileError> {
    let mut all = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut open = vec![(String::new(), files.find("/")?)];
    while let Some((above, folder)) = open.pop() {
        let names = match files.names(&folder, MAX_NAMES_BYTES) {
            Ok(names) => names.names,
            Err(ImageFileError::Unreadable(_)) => continue,
            Err(error) => return Err(error),
        };
        for name in names {
            let path = format!("{above}/{}", name.name);
            let node = files.look(&name)?;
            let modified = node.as_ref().map_or(0, |node| node.modified);
            let (mut bytes, mut sha256) = (0, "-".to_owned());
            let kind = match node.map(|node| node.kind) {
                Ok(NodeKind::Folder) => {
                    if seen.insert(name.number) {
                        let folder = Found {
                            name: String::new(),
                            number: name.number,
                            sequence: name.sequence,
                        };
                        open.push((path.clone(), folder));
                    }
                    "folder"
                }
                Ok(NodeKind::Link) => "link",
                Ok(NodeKind::File {
                    content: Ok(content),
                    ..
                }) => {
                    bytes = content.bytes;
                    sha256 = hash(files, &content, most);
                    "file"
                }
                Ok(NodeKind::File {
                    content: Err(why), ..
                })
                | Err(why) => match why {
                    ImageUnreadable::Compressed => "compressed",
                    ImageUnreadable::Encrypted => "encrypted",
                    ImageUnreadable::Unsupported => "unsupported",
                    ImageUnreadable::Link => "link",
                    ImageUnreadable::Damaged => "damaged",
                },
            };
            let line = Line {
                kind,
                bytes,
                modified: i128::from(modified) - EPOCH_TICKS,
                sha256,
            };
            all.insert(path, line);
        }
    }
    Ok(all)
}

/// Of a damaged file only the first bytes: it may claim to have petabytes.
const MOST_READ: u64 = 256 << 10;

fn hash(files: &mut Files, content: &Content, most: u64) -> String {
    let mut sha = Sha256::new();
    let mut at = 0;
    let mut part = vec![0; 64 << 10];
    while at < content.bytes.min(most) {
        let len = (content.bytes - at).min(part.len() as u64) as usize;
        if files.read(content, at, &mut part[..len]).is_err() {
            return "unread".to_owned();
        }
        sha.update(&part[..len]);
        at += len as u64;
    }
    sha.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn compare(found: &BTreeMap<String, Line>, expected: &BTreeMap<String, Line>) {
    for (path, line) in expected {
        assert_eq!(found.get(path), Some(line), "{path}");
    }
    let more: Vec<_> = found
        .keys()
        .filter(|path| !expected.contains_key(*path))
        .collect();
    assert!(more.is_empty(), "{more:?}");
}

#[test]
fn a_volume_is_read_as_the_driver_reads_it() {
    let expected = listed(SMALL_LIST);
    assert!(expected.len() > 170);
    let mut files = open(Vec::new());
    compare(&walk(&mut files, u64::MAX).unwrap(), &expected);
    // More pieces than one record can describe, so its attributes are in several.
    let count = pieces(&mut files, "in pieces.bin");
    assert!(count > 256, "{count}");
}

fn pieces(files: &mut Files, path: &str) -> usize {
    let found = files.find(path).unwrap();
    match files.node(&found).unwrap().kind {
        NodeKind::File {
            content: Ok(content),
            ..
        } => content.pieces(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_volume_is_read_out_of_a_disk_with_partitions() {
    let volume = small();
    let sectors = volume.len() as u64 / 512;
    let first = 34 + 100;
    let mut bytes = gpt_disk(
        first + sectors + 100,
        &[(MSR, 34, first - 1), (BASIC, first, first + sectors - 1)],
    );
    let at = first as usize * 512;
    bytes[at..at + volume.len()].copy_from_slice(&volume);
    let bytes = Arc::new(bytes);

    let found = partitions(disk(bytes.clone(), Vec::new())).unwrap();
    let [reserved, data] = &found.partitions[..] else {
        panic!("{found:?}");
    };
    assert_eq!((reserved.number, reserved.readable), (1, false));
    assert_eq!(reserved.file_system, None);
    assert_eq!((data.number, data.readable), (2, true));
    assert_eq!(data.bytes, volume.len() as u64);
    assert_eq!(data.file_system.as_deref(), Some("NTFS"));
    assert_eq!(data.label.as_deref(), Some("Test Ä"));

    let mut files = Files::open(disk(bytes.clone(), Vec::new()), 2).unwrap();
    compare(&walk(&mut files, u64::MAX).unwrap(), &listed(SMALL_LIST));
    let other = |number| Files::open(disk(bytes.clone(), Vec::new()), number).err();
    assert!(matches!(
        other(1),
        Some(ImageFileError::Unreadable(ImageUnreadable::Unsupported))
    ));
    assert!(matches!(other(3), Some(ImageFileError::NoPartition)));
}

#[test]
fn a_volume_that_is_the_whole_image_is_partition_0() {
    let found = partitions(disk(small(), Vec::new())).unwrap();
    assert_eq!(found.partitions.len(), 1);
    assert_eq!(found.partitions[0].number, 0);
    assert!(found.partitions[0].readable);
}

#[test]
fn folders_come_first_and_large_ones_in_parts() {
    let mut files = open(Vec::new());
    let root = files.entries("/", None).unwrap();
    let names: Vec<_> = root.entries.iter().map(|it| it.name.as_str()).collect();
    let expected = [
        "Folder",
        "junction",
        "many",
        "packed",
        "compact.exe",
        "in pieces.bin",
        "sparse.bin",
        "streams.txt",
        "unknown.dat",
    ];
    assert_eq!(names, expected);
    assert_eq!(root.next, None);
    let of = |name: &str| root.entries.iter().find(|it| it.name == name).unwrap();
    assert_eq!(of("junction").kind, ImageEntryKind::Link);
    assert_eq!(of("junction").unreadable, Some(ImageUnreadable::Link));
    assert_eq!(of("sparse.bin").size, Some(3 << 20));
    assert_eq!(of("sparse.bin").unreadable, None);
    // The size of the real file, never that of an empty one.
    assert_eq!(of("compact.exe").size, Some(9000));
    assert_eq!(
        of("compact.exe").unreadable,
        Some(ImageUnreadable::Compressed)
    );

    let part = files.entries("many", Some("140")).unwrap();
    assert_eq!(part.entries.len(), 10);
    assert_eq!(part.entries[0].name, "file number 000140.txt");
    for cursor in ["151", "-1", "x", "", "99999999999999999999999"] {
        let answer = files.entries("many", Some(cursor));
        assert!(matches!(answer, Err(ImageFileError::Query)), "{cursor}");
    }
}

#[test]
fn a_path_leads_only_to_what_is_there() {
    let mut files = open(Vec::new());
    for path in ["Folder/a/b/c/deep.bin", "/Folder//a/b/c/deep.bin/"] {
        assert_eq!(files.find(path).unwrap().name, "deep.bin");
    }
    for path in [
        "folder",
        "Folder/..",
        "Folder/.",
        "$MFT",
        "junction/plain.txt",
        "Folder/plain.txt/x",
        "Folder/a\\b",
    ] {
        let found = files.find(path);
        assert!(matches!(found, Err(ImageFileError::NotFound)), "{path}");
    }
    let file = files.entries("Folder/plain.txt", None);
    assert!(matches!(file, Err(ImageFileError::NotFound)));
    let link = files.entries("junction", None);
    assert!(matches!(
        link,
        Err(ImageFileError::Unreadable(ImageUnreadable::Link))
    ));
}

/// Where the record of a file begins. The table is in pieces here, too, so it is searched for.
fn record_of(path: &str) -> usize {
    let bytes = small();
    let number = open(Vec::new()).find(path).unwrap().number as u32;
    let is_it = |at: &usize| {
        bytes[*at..].starts_with(b"FILE")
            && bytes[at + 22] & 1 != 0
            && bytes[at + 44..at + 48] == number.to_le_bytes()
    };
    let places: Vec<_> = (0..bytes.len()).step_by(512).filter(is_it).collect();
    let [at] = places[..] else {
        panic!("{places:?}");
    };
    at
}

/// Where the first attribute of this kind stands in a record.
fn attribute(record: usize, kind: u32) -> usize {
    let bytes = small();
    let int = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let mut at = record + usize::from(bytes[record + 20]);
    while int(at) != kind {
        assert_ne!(int(at), u32::MAX);
        at += int(at + 4) as usize;
    }
    at
}

const DATA: u32 = 0x80;

#[test]
fn bytes_that_were_never_written_are_zeros_and_not_what_the_disk_holds() {
    let path = "Folder/a/b/c/deep.bin";
    let data = attribute(record_of(path), DATA);
    let mut whole = vec![0; 5000];
    for written in [0_u64, 1, 700, 5000] {
        let mut files = open(vec![(data + 56, written.to_le_bytes().to_vec())]);
        let found = files.find(path).unwrap();
        let NodeKind::File {
            content: Ok(content),
            ..
        } = files.node(&found).unwrap().kind
        else {
            panic!("readable");
        };
        files.read(&content, 0, &mut whole).unwrap();
        let written = written as usize;
        assert!(whole[written..].iter().all(|byte| *byte == 0));
        assert!(whole[..written].iter().all(|byte| *byte != 0));
    }
}

#[test]
fn what_does_not_fit_together_is_damaged_and_never_a_shorter_file() {
    let record = record_of("Folder/a/b/c/deep.bin");
    let data = attribute(record, DATA);
    let int = |value: u64| value.to_le_bytes().to_vec();
    for (what, at, change) in [
        ("larger than its clusters", data + 48, int(6000)),
        ("ends before it begins", data + 24, int(3)),
        ("begins later", data + 16, int(1)),
        ("written beyond its end", data + 56, int(5001)),
        ("another use of the record", record + 16, vec![0xEE]),
        ("not in use", record + 22, vec![0]),
        ("part of another file", record + 32, vec![30]),
        ("half written", record + 510, vec![0xEE, 0xEE]),
        ("not a record", record, b"BAAD".to_vec()),
    ] {
        let mut files = open(vec![(at, change)]);
        let entries = files.entries("Folder/a/b/c", None).unwrap().entries;
        assert_eq!(entries.len(), 1, "{what}");
        assert_eq!(
            entries[0].unreadable,
            Some(ImageUnreadable::Damaged),
            "{what}"
        );
    }
}

#[test]
fn an_encrypted_file_is_named_so() {
    let data = attribute(record_of("Folder/a/b/c/deep.bin"), DATA);
    let mut files = open(vec![(data + 12, vec![0, 0x40])]);
    let entries = files.entries("Folder/a/b/c", None).unwrap().entries;
    assert_eq!(entries[0].unreadable, Some(ImageUnreadable::Encrypted));
    assert_eq!(entries[0].size, Some(5000));
}

#[test]
fn a_file_of_a_cloud_service_is_read_only_when_all_of_it_is_here() {
    let record = record_of("unknown.dat");
    let tag = attribute(record, 0xC0) + 24;
    let cloud = (tag, 0x9000_301A_u32.to_le_bytes().to_vec());
    let state = |changes: Vec<(usize, Vec<u8>)>| {
        let entries = open(changes).entries("/", None).unwrap().entries;
        let entry = entries.into_iter().find(|it| it.name == "unknown.dat");
        entry.unwrap().unreadable
    };
    assert_eq!(state(vec![cloud.clone()]), None);
    let missing = Some(ImageUnreadable::Unsupported);
    let written = (attribute(record, DATA) + 56, vec![0; 8]);
    assert_eq!(state(vec![cloud.clone(), written]), missing);
    // `$STANDARD_INFORMATION` stands first, its flags at 32 of its value.
    let offline = (attribute(record, 0x10) + 24 + 33, vec![0x14]);
    assert_eq!(state(vec![cloud, offline]), missing);
}

/// xorshift, so that a failure can be made again.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }
}

const VARIANTS: u32 = 5000;

/// Changes where they hurt: the boot sector, the records and the folders, one to eight of them.
fn damage(random: &mut Random, places: &[(usize, usize)]) -> Vec<(usize, Vec<u8>)> {
    const EDGES: [u64; 12] = [
        0,
        1,
        2,
        5,
        7,
        24,
        0x7F,
        0xFF,
        0x7FFF,
        0xFFFF_FFFF,
        1 << 40,
        u64::MAX,
    ];
    let count = 1 + random.below(8);
    let mut changes = Vec::new();
    for _ in 0..count {
        let (from, len) = places[random.below(places.len())];
        let at = from + random.below(len);
        let width = 1 << random.below(4);
        let value = match random.below(3) {
            0 => EDGES[random.below(EDGES.len())],
            _ => random.0,
        };
        changes.push((at, value.to_le_bytes()[..width].to_vec()));
    }
    changes
}

#[test]
fn thousands_of_damaged_volumes_are_read_without_a_crash_or_a_loop() {
    let bytes = small();
    let mut places = Vec::new();
    for at in (0..bytes.len()).step_by(512) {
        let sign = &bytes[at..at + 4];
        // Of the records only those in use, or most changes would hit nothing.
        if sign == b"FILE" && bytes[at + 22] & 1 != 0 {
            places.push((at, 400));
        } else if sign == b"INDX" {
            places.push((at, 4096));
        }
    }
    assert!(places.len() > 200);
    // The table and the folders everything else hangs on are hit more often.
    let table = u64::from_le_bytes(bytes[48..56].try_into().unwrap()) as usize * 512;
    for _ in 0..20 {
        places.extend([(0, 90), (table, 400), (table + 5 * 1024, 700)]);
    }
    let next = AtomicU32::new(0);
    let opened = AtomicU32::new(0);
    let begin = Instant::now();
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get().min(8));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, Ordering::Relaxed);
                if seed >= VARIANTS {
                    return;
                }
                let mut random = Random(u64::from(seed).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                let memory = Memory {
                    bytes: small(),
                    changes: damage(&mut random, &places),
                };
                let started = Instant::now();
                let deadline = started + Duration::from_secs(5);
                let disk = Disk::new(Box::new(memory), Some(deadline));
                if let Ok(mut files) = Files::open(disk, WHOLE) {
                    opened.fetch_add(1, Ordering::Relaxed);
                    let _ = walk(&mut files, MOST_READ);
                    let _ = files.entries("/", None);
                }
                let took = started.elapsed();
                assert!(took < Duration::from_secs(20), "variant {seed}: {took:?}");
            });
        }
    });
    let opened = opened.into_inner();
    println!("{opened} of {VARIANTS} opened, {:?}", begin.elapsed());
    assert!(opened > VARIANTS / 4, "{opened}");
}

/// Every image a container made (`make.py clusters many pieces big`), named by its folder. Prints how
/// long it takes.
#[test]
#[ignore = "needs images of some GiB in HANGAR_NTFS_IMAGES"]
fn large_images_of_a_container_are_read_whole() {
    let folder = std::env::var("HANGAR_NTFS_IMAGES").expect("the folder with the images");
    let mut count = 0;
    for entry in fs::read_dir(Path::new(&folder)).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "img") {
            continue;
        }
        let text = fs::read_to_string(path.with_extension("txt")).unwrap();
        let expected = listed(text.leak());
        let file = File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        let begin = Instant::now();
        let mut files = Files::open(Disk::new(Box::new(OnDisk(file, len)), None), WHOLE).unwrap();
        let pieces = files.0.volume().table.len();
        let found = walk(&mut files, u64::MAX).unwrap();
        let took = begin.elapsed();
        compare(&found, &expected);
        if path.ends_with("pieces.img") {
            println!("{} pieces", self::pieces(&mut files, "in pieces.bin"));
        }
        println!(
            "{}: {} entries, file table in {pieces} pieces, {took:?}",
            path.display(),
            found.len()
        );
        count += 1;
    }
    assert!(count > 0);
}

/// Also while everything comes out of the blocks that are kept, which asks nobody else.
#[test]
fn reading_ends_when_the_watch_says_so() {
    use hangar_backup_disk::ReadAt as _;
    let asked = Arc::new(AtomicU32::new(0));
    let count = asked.clone();
    let mut disk = disk(small(), Vec::new()).watched_by(Box::new(move || {
        (count.fetch_add(1, Ordering::Relaxed) >= 3).then_some(Failure::Gone)
    }));
    let reads = (0..10_000)
        .take_while(|_| disk.read_at(0, 1).is_ok())
        .count();
    assert!(reads < 1000, "{reads}");
    assert_eq!(asked.load(Ordering::Relaxed), 4);
    assert!(matches!(disk.take_failure(), Some(Failure::Gone)));
}
