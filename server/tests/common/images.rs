//! Images of disks on the server, whole ones and ones nobody but an attacker makes.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use hangar_backup_disk::testing::{gpt_disk, BASIC};
use hangar_backup_protocol::image::{Block, ImagePage, ImagePart, IMAGE_BLOCK_BYTES};
use hangar_backup_protocol::{
    BackupKind, ImageSettings, JobSettings, Method, Retention, RunState, Trigger,
};
use hangar_backup_server::store::NewRun;
use serde_json::Value;

use super::backups::*;
use super::{folder_of, Answer, Server};

pub const BLOCK: usize = IMAGE_BLOCK_BYTES as usize;

/// A disk with the volume in its only partition, and the number of a block in which the second half
/// of `sparse.bin` begins, but no list of a folder and no record lies.
pub fn disk() -> (Vec<u8>, usize) {
    let packed = include_bytes!("../fixtures/ntfs/small.img.zst");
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

pub fn chunk_files(data: &Path) -> HashSet<PathBuf> {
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

pub struct Setup {
    pub server: Server,
    pub cookie: String,
    pub snapshot: i64,
    /// Where the block with the second half of `sparse.bin` is kept.
    pub late: PathBuf,
}

impl Setup {
    pub async fn new(test: &str) -> Self {
        let (image, late) = disk();
        let (mut setup, files) = Self::with(test, &image).await;
        setup.late = files[late].clone();
        setup
    }

    /// A backup of the image, and the file of each block with data.
    pub async fn with(test: &str, image: &[u8]) -> (Self, Vec<PathBuf>) {
        Self::on(Server::start(test).await, test, image).await
    }

    pub async fn on(server: Server, test: &str, image: &[u8]) -> (Self, Vec<PathBuf>) {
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

    pub async fn get(&self, route: &str) -> Answer {
        let path = format!("/snapshots/{}/image/{route}", self.snapshot);
        self.server
            .web("GET", &path, &self.cookie, Value::Null)
            .await
    }

    pub async fn refused(&self, route: &str, status: u16, code: &str) {
        let answer = self.get(route).await;
        assert_eq!((answer.status, answer.code()), (status, code), "{route}");
    }
}

/// For a query.
pub fn escaped(path: &str) -> String {
    path.bytes().map(|byte| format!("%{byte:02X}")).collect()
}

const SECTOR: usize = 512;
const RECORD: usize = 1024;
/// Of the index of a crowd, the largest there is.
const NODE: usize = 64 * 1024;

fn number(bytes: &[u8], at: usize, len: usize) -> u64 {
    (0..len).fold(0, |all, byte| {
        all | u64::from(bytes[at + byte]) << (8 * byte)
    })
}

fn units(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// A volume that ends with a block, with clusters of one sector.
fn volume() -> Vec<u8> {
    let packed = include_bytes!("../fixtures/ntfs/small.img.zst");
    let mut volume = zstd::decode_all(&packed[..]).unwrap();
    assert_eq!(volume[13], 1);
    volume.resize(volume.len().next_multiple_of(BLOCK), 0);
    volume
}

/// A file of `/many`: where its record is, and its number with the use of it.
#[derive(Clone, Copy)]
pub struct Record {
    at: usize,
    reference: u64,
}

pub fn records(volume: &[u8]) -> Vec<Record> {
    let mut all = Vec::new();
    for file in 0..150 {
        let name = units(&format!("file number {file:06}.txt"));
        let found = (0..volume.len() - RECORD).step_by(SECTOR).find(|at| {
            let record = &volume[*at..at + RECORD];
            record.starts_with(b"FILE") && record.windows(name.len()).any(|part| part == name)
        });
        let at = found.unwrap();
        let reference = number(volume, at + 44, 4) | number(volume, at + 16, 2) << 48;
        all.push(Record { at, reference });
    }
    all
}

fn inside(kind: u32, name: &str, value: &[u8], instance: u16) -> Vec<u8> {
    let name = units(name);
    let at = (24 + name.len()).next_multiple_of(8);
    let mut attribute = vec![0; (at + value.len()).next_multiple_of(8)];
    let len = attribute.len() as u32;
    attribute[..4].copy_from_slice(&kind.to_le_bytes());
    attribute[4..8].copy_from_slice(&len.to_le_bytes());
    attribute[9] = (name.len() / 2) as u8;
    attribute[10] = 24;
    attribute[14..16].copy_from_slice(&instance.to_le_bytes());
    attribute[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
    attribute[20] = at as u8;
    attribute[24..24 + name.len()].copy_from_slice(&name);
    attribute[at..at + value.len()].copy_from_slice(value);
    attribute
}

/// One whose value lies in `runs`, each a number of clusters and the first of them.
fn outside(kind: u32, name: &str, runs: &[(u32, u32)], instance: u16) -> Vec<u8> {
    let name = units(name);
    let at = 64 + name.len();
    let (mut list, mut before, mut clusters) = (Vec::new(), 0, 0);
    for (count, first) in runs {
        list.push(0x44);
        list.extend(count.to_le_bytes());
        list.extend((i64::from(*first) - before).to_le_bytes()[..4].iter());
        before = i64::from(*first);
        clusters += u64::from(*count);
    }
    let mut attribute = vec![0; (at + list.len() + 1).next_multiple_of(8)];
    let len = attribute.len() as u32;
    attribute[..4].copy_from_slice(&kind.to_le_bytes());
    attribute[4..8].copy_from_slice(&len.to_le_bytes());
    attribute[8] = 1;
    attribute[9] = (name.len() / 2) as u8;
    attribute[10] = 64;
    attribute[14..16].copy_from_slice(&instance.to_le_bytes());
    attribute[24..32].copy_from_slice(&(clusters - 1).to_le_bytes());
    attribute[32] = at as u8;
    for field in [40, 48, 56] {
        let bytes = clusters * SECTOR as u64;
        attribute[field..field + 8].copy_from_slice(&bytes.to_le_bytes());
    }
    attribute[64..at].copy_from_slice(&name);
    attribute[at..at + list.len()].copy_from_slice(&list);
    attribute
}

/// Gives a record other attributes.
fn fill(volume: &mut [u8], record: Record, is_folder: bool, attributes: &[Vec<u8>]) {
    let first = record.at + number(volume, record.at + 20, 2) as usize;
    let mut all = attributes.concat();
    all.extend([0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0]);
    let end = first + all.len();
    assert!(end <= record.at + SECTOR - 2, "{}", all.len());
    volume[first..end].copy_from_slice(&all);
    volume[record.at + 22] = if is_folder { 3 } else { 1 };
    let used = ((end - record.at) as u32).to_le_bytes();
    volume[record.at + 24..record.at + 28].copy_from_slice(&used);
}

/// The volume, whose first file of `/many` has a list of attributes with so many entries of a kind
/// nobody knows. `runs`: how often the same clusters are named.
pub fn list_of_unknown(entries: usize, runs: usize) -> Vec<u8> {
    const ENTRY: usize = 32;
    assert_eq!(entries % (SECTOR / ENTRY), 0);
    let mut volume = volume();
    let first = (volume.len() / SECTOR) as u32;
    let mut entry = [0; ENTRY];
    (entry[0], entry[4], entry[7]) = (0x77, ENTRY as u8, 26);
    volume.extend(entry.repeat(entries));
    volume.resize(volume.len().next_multiple_of(BLOCK), 0);
    let clusters = (entries * ENTRY / SECTOR) as u32;
    // Each run begins one cluster beside the last: one at the same place is read as a hole.
    let runs: Vec<_> = (0..runs as u32)
        .map(|run| (clusters - run.min(1), first + run % 2))
        .collect();
    let list = outside(0x20, "", &runs, 1);
    let record = records(&volume)[0];
    let attributes = [inside(0x10, "", &[0; 48], 0), list];
    fill(&mut volume, record, false, &attributes);
    volume
}

/// A name in a folder, and the file of `/many` it is said to be.
pub struct Named {
    pub name: String,
    /// 1 for a long name, 2 for a short one (8.3).
    pub space: u8,
    pub record: usize,
}

/// Makes the last `folders` files of `/many` into folders that all have the same names in them.
pub fn crowd(volume: &mut Vec<u8>, folders: usize, names: impl Iterator<Item = Named>) {
    let records = records(volume);
    let mut names = names.peekable();
    let first = (volume.len() / SECTOR) as u32;
    let mut place = 0_u64;
    while names.peek().is_some() {
        let mut node = vec![0; NODE];
        let (marks, begin) = (40, 304);
        node[..4].copy_from_slice(b"INDX");
        node[4] = marks as u8;
        node[6] = (NODE / SECTOR + 1) as u8;
        node[16..24].copy_from_slice(&place.to_le_bytes());
        let mut at = begin;
        // With room for the longest name and the last entry.
        while at + 700 < NODE {
            let Some(named) = names.next() else { break };
            let name = units(&named.name);
            let key = 66 + name.len();
            let len = (16 + key).next_multiple_of(8);
            let reference = records[named.record].reference;
            node[at..at + 8].copy_from_slice(&reference.to_le_bytes());
            node[at + 8..at + 10].copy_from_slice(&(len as u16).to_le_bytes());
            node[at + 10..at + 12].copy_from_slice(&(key as u16).to_le_bytes());
            node[at + 16 + 64] = (name.len() / 2) as u8;
            node[at + 16 + 65] = named.space;
            node[at + 16 + 66..at + 16 + key].copy_from_slice(&name);
            at += len;
        }
        let clusters = (NODE / SECTOR) as u64;
        // The last entry has no name. It leads to the next node.
        node[at + 8] = 16;
        node[at + 12] = 2;
        if names.peek().is_some() {
            node[at + 8] = 24;
            node[at + 12] = 3;
            node[at + 16..at + 24].copy_from_slice(&(place + clusters).to_le_bytes());
            at += 8;
        }
        at += 16;
        node[24..28].copy_from_slice(&(begin as u32 - 24).to_le_bytes());
        node[28..32].copy_from_slice(&(at as u32 - 24).to_le_bytes());
        node[marks] = 1;
        for sector in 0..NODE / SECTOR {
            let (end, kept) = (sector * SECTOR + SECTOR - 2, marks + 2 + 2 * sector);
            node.copy_within(end..end + 2, kept);
            node[end..end + 2].copy_from_slice(&[1, 0]);
        }
        volume.extend(node);
        place += clusters;
    }
    volume.resize(volume.len().next_multiple_of(BLOCK), 0);
    let mut root = [0; 56];
    root[0] = 0x30;
    root[8..12].copy_from_slice(&(NODE as u32).to_le_bytes());
    // One entry without a name, which leads to the first node.
    for (at, byte) in [
        (4, 1),
        (16, 16),
        (20, 40),
        (24, 40),
        (28, 1),
        (40, 24),
        (44, 3),
    ] {
        root[at] = byte;
    }
    for record in &records[records.len() - folders..] {
        let attributes = [
            inside(0x10, "", &[0; 48], 0),
            inside(0x90, "$I30", &root, 1),
            outside(0xA0, "$I30", &[(place as u32, first)], 2),
        ];
        fill(volume, *record, true, &attributes);
    }
}
