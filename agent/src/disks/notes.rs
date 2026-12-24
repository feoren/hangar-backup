//! What the agent remembers about whole disks across restarts: the table a disk had when an order
//! to write it was taken, the answer to that order until the server has it, and which table each
//! backed up disk had. An identity alone can be shared by two disks; the table tells them apart.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::disk::DiskId;
use hangar_backup_protocol::ChunkId;
use serde::{Deserialize, Serialize};

use super::write::Target;
use super::DiskError;
use crate::access::write_private;
use crate::image::Blocks;

const FILE: &str = "disks.json";
/// Orders that were withdrawn are never answered; only the latest are kept.
const MOST_ORDERS: usize = 64;
/// What of a disk is compared: the master boot record and the whole partition table, whatever the
/// sector size.
const TABLE_BYTES: u64 = 64 * 1024;

/// A restore and a backup may note something at the same time.
static TURN: Mutex<()> = Mutex::new(());

#[derive(Default, Serialize, Deserialize)]
struct Noted {
    orders: Vec<Order>,
    disks: Vec<Disk>,
}

#[derive(Serialize, Deserialize)]
struct Order {
    /// The server the order is of; another one counts its commands from 1 too.
    origin: String,
    command: i64,
    /// The start of the target when the order was taken.
    table: Option<ChunkId>,
    result: Option<CommandResult>,
}

#[derive(Serialize, Deserialize)]
struct Disk {
    id: DiskId,
    /// Empty for a disk without a table.
    table: String,
}

#[derive(Clone)]
pub struct Notes {
    dir: PathBuf,
    origin: String,
}

impl Notes {
    pub fn new(dir: &Path, origin: &str) -> Self {
        Self {
            dir: dir.to_owned(),
            origin: origin.to_owned(),
        }
    }

    fn load(&self) -> io::Result<Noted> {
        match fs::read(self.dir.join(FILE)) {
            Ok(text) => Ok(serde_json::from_slice(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Noted::default()),
            Err(error) => Err(error),
        }
    }

    /// Complete or as it was before.
    fn change<T>(&self, change: impl FnOnce(&mut Noted) -> T) -> io::Result<T> {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut noted = self.load()?;
        let answer = change(&mut noted);
        let excess = noted.orders.len().saturating_sub(MOST_ORDERS);
        noted.orders.drain(..excess);
        let path = self.dir.join(FILE);
        let temporary = path.with_added_extension("tmp");
        let _ = fs::remove_file(&temporary);
        write_private(&temporary, &serde_json::to_vec(&noted)?)?;
        fs::rename(&temporary, &path)?;
        #[cfg(unix)]
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(answer)
    }

    fn is(&self, order: &Order, command: i64) -> bool {
        order.command == command && order.origin == self.origin
    }

    /// Before anything is written for an order. One that was taken before, and cut off, only goes
    /// on where the target still is what it was then, or has no table any more because the writing
    /// had begun: another disk may answer to the same identity by now.
    pub fn accept(&self, command: i64, target: &mut dyn Target) -> Result<(), DiskError> {
        let len = usize::try_from(TABLE_BYTES.min(target.len())).unwrap_or(0);
        let mut start = vec![0; len];
        target.read_at(0, &mut start).map_err(DiskError::Open)?;
        let now = ChunkId::of(&start);
        let empty = start
            .iter()
            .take(2 * target.sector() as usize)
            .all(|byte| *byte == 0);
        let same = self
            .change(|noted| {
                let known = noted.orders.iter().find(|order| self.is(order, command));
                match known {
                    Some(order) => empty || order.table == Some(now),
                    None => {
                        noted.orders.push(Order {
                            origin: self.origin.clone(),
                            command,
                            table: Some(now),
                            result: None,
                        });
                        true
                    }
                }
            })
            .map_err(DiskError::Open)?;
        match same {
            true => Ok(()),
            false => Err(DiskError::Replaced),
        }
    }

    /// Noted before the answer is sent: the order must not run a second time because the answer
    /// got lost on the way.
    pub fn answer(&self, command: i64, result: &CommandResult) -> io::Result<()> {
        self.change(|noted| {
            let known = noted
                .orders
                .iter_mut()
                .find(|order| self.is(order, command));
            match known {
                Some(order) => order.result = Some(result.clone()),
                None => noted.orders.push(Order {
                    origin: self.origin.clone(),
                    command,
                    table: None,
                    result: Some(result.clone()),
                }),
            }
        })
    }

    /// The answers the server does not have yet.
    pub fn answers(&self) -> Vec<(i64, CommandResult)> {
        let noted = self.load().unwrap_or_default();
        noted
            .orders
            .into_iter()
            .filter(|order| order.origin == self.origin)
            .filter_map(|order| Some((order.command, order.result?)))
            .collect()
    }

    /// The server has the answer. Without a note of the order nothing is written.
    pub fn forget(&self, command: i64) -> io::Result<()> {
        let noted = self.load()?;
        if !noted.orders.iter().any(|order| self.is(order, command)) {
            return Ok(());
        }
        self.change(|noted| noted.orders.retain(|order| !self.is(order, command)))
    }

    /// Whether the disk of this identity had another table when it was backed up the last time.
    pub fn replaced(&self, id: &DiskId, table: &str) -> bool {
        let noted = self.load().unwrap_or_default();
        noted
            .disks
            .iter()
            .any(|disk| disk.id == *id && disk.table != table)
    }

    pub fn backed_up(&self, id: &DiskId, table: &str) -> io::Result<()> {
        self.change(|noted| {
            noted.disks.retain(|disk| disk.id != *id);
            noted.disks.push(Disk {
                id: id.clone(),
                table: table.to_owned(),
            });
        })
    }
}

/// The GUID of the partition table of a disk, or the signature of its master boot record; empty
/// when it has neither.
pub fn table_of(source: &mut (impl Blocks + ?Sized)) -> String {
    let len = u32::try_from(source.len().min(8192)).unwrap_or(0);
    let Ok(start) = source.read_at(0, len) else {
        return String::new();
    };
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    for sector in [512, 4096] {
        if start.get(sector..sector + 8) == Some(b"EFI PART".as_slice()) {
            return start
                .get(sector + 56..sector + 72)
                .map_or_else(String::new, hex);
        }
    }
    match (start.get(440..444), start.get(510..512)) {
        (Some(signature), Some([0x55, 0xAA])) if signature != [0; 4] => hex(signature),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::write::memory::Disk as Memory;
    use super::*;
    use crate::image::SourceError;
    use crate::testutil::TempDir;

    fn restored() -> CommandResult {
        CommandResult::Restored {
            files: 1,
            bytes: 5,
            kept: 0,
            failed: 0,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn an_order_cut_off_goes_on_only_on_the_disk_it_was_taken_for() {
        let dir = TempDir::new("disk-notes");
        let notes = Notes::new(dir.path(), "here");
        let mut disk = Memory::new(1 << 20, 512);
        notes.accept(4, &mut disk).unwrap();
        // After a restart, nothing written yet.
        let notes = Notes::new(dir.path(), "here");
        notes.accept(4, &mut disk).unwrap();
        // Another disk that answers to the same identity.
        let mut twin = Memory::new(1 << 20, 512);
        twin.bytes[600] = 1;
        assert!(matches!(
            notes.accept(4, &mut twin),
            Err(DiskError::Replaced)
        ));
        // Another order, and the same number of another server.
        notes.accept(5, &mut twin).unwrap();
        Notes::new(dir.path(), "there")
            .accept(4, &mut twin)
            .unwrap();
        // The writing had begun: the start is empty.
        disk.bytes[..1024].fill(0);
        notes.accept(4, &mut disk).unwrap();
    }

    #[test]
    fn an_answer_is_kept_until_the_server_has_it() {
        let dir = TempDir::new("disk-answers");
        let notes = Notes::new(dir.path(), "here");
        notes.answer(7, &restored()).unwrap();
        let again = Notes::new(dir.path(), "here");
        assert_eq!(again.answers().len(), 1);
        assert!(Notes::new(dir.path(), "there").answers().is_empty());
        again.forget(7).unwrap();
        assert!(again.answers().is_empty());
    }

    struct Start(Vec<u8>);

    impl Blocks for Start {
        fn len(&self) -> u64 {
            self.0.len() as u64
        }

        fn read_at(&mut self, at: u64, len: u32) -> Result<Vec<u8>, SourceError> {
            Ok(self.0[at as usize..][..len as usize].to_vec())
        }
    }

    #[test]
    fn another_table_on_the_disk_of_an_identity_is_noticed() {
        let dir = TempDir::new("disk-tables");
        let notes = Notes::new(dir.path(), "");
        let id = DiskId {
            serial: "S1".to_owned(),
            bytes: 8192,
        };
        let mut gpt = vec![0; 8192];
        gpt[512..520].copy_from_slice(b"EFI PART");
        gpt[512 + 56] = 0xAB;
        let first = table_of(&mut Start(gpt.clone()));
        assert!(first.starts_with("ab"));
        assert!(!notes.replaced(&id, &first));
        notes.backed_up(&id, &first).unwrap();
        assert!(!notes.replaced(&id, &first));
        gpt[512 + 56] = 0xCD;
        assert!(notes.replaced(&id, &table_of(&mut Start(gpt))));
        let mut mbr = vec![0; 8192];
        mbr[440] = 1;
        mbr[510..512].copy_from_slice(&[0x55, 0xAA]);
        assert_eq!(table_of(&mut Start(mbr)), "01000000");
    }
}
