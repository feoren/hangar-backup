//! The note of the backup that runs, so it goes on after a restart of the agent, of the computer or
//! after an update.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use hangar_backup_protocol::{BackupKind, RunState, Trigger};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::access::write_private;
use crate::backup::Order;

const FILE: &str = "running.json";

#[derive(Serialize, Deserialize)]
struct Stored {
    /// The server the run belongs to; another one knows nothing of it.
    origin: String,
    job_id: i64,
    kind: BackupKind,
    trigger: Trigger,
    until: Option<Timestamp>,
    after: Option<i64>,
    broken: u32,
    hand: bool,
    /// `None` until the server has named the run.
    run_id: Option<i64>,
}

impl Stored {
    fn new(origin: &str, order: &Order, run_id: Option<i64>) -> Self {
        Self {
            origin: origin.to_owned(),
            job_id: order.job_id,
            kind: order.kind,
            trigger: order.trigger,
            until: order.until,
            after: order.after,
            broken: order.broken,
            hand: order.hand,
            run_id,
        }
    }

    fn is_for(&self, order: &Order) -> bool {
        self.job_id == order.job_id && self.kind == order.kind
    }

    fn order(&self) -> Order {
        Order {
            job_id: self.job_id,
            kind: self.kind,
            trigger: self.trigger,
            until: self.until,
            after: self.after,
            broken: self.broken,
            hand: self.hand,
        }
    }
}

/// Complete or as it was before.
pub fn save(dir: &Path, origin: &str, order: &Order, run_id: Option<i64>) -> std::io::Result<()> {
    let text = serde_json::to_vec(&Stored::new(origin, order, run_id))?;
    write(dir, FILE, &text)
}

const LATER: &str = "later.json";

fn put_off(dir: &Path) -> Vec<Stored> {
    fs::read(dir.join(LATER))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// Notes a backup that ended for a pause and is made after it, so that neither a restart nor the
/// backup of another job makes the agent forget it.
pub fn put_off_until_later(dir: &Path, origin: &str, order: &Order) -> std::io::Result<()> {
    let mut all = put_off(dir);
    all.retain(|other| other.origin == origin && !other.is_for(order));
    all.push(Stored::new(origin, order, None));
    write(dir, LATER, &serde_json::to_vec(&all)?)
}

/// This backup begins now, or is not wanted any more.
pub fn no_longer_later(dir: &Path, order: &Order) -> std::io::Result<()> {
    let mut all = put_off(dir);
    let before = all.len();
    all.retain(|other| !other.is_for(order));
    if all.len() == before {
        return Ok(());
    }
    write(dir, LATER, &serde_json::to_vec(&all)?)
}

/// What an earlier agent has put off. Their time is claimed anew when they are taken.
pub fn load_later(dir: &Path, origin: &str) -> Vec<Order> {
    let all = put_off(dir);
    let ours = all.iter().filter(|stored| stored.origin == origin);
    ours.map(|stored| Order {
        until: None,
        ..stored.order()
    })
    .collect()
}

pub fn clear(dir: &Path) {
    let _ = fs::remove_file(dir.join(FILE));
}

const PROGRAMS: &str = "programs.json";

/// Notes that the programs of a job run at this time (ms), for [`programs_ran`]. What is older than
/// `keep_ms` goes.
pub fn note_programs(dir: &Path, job_id: i64, now_ms: i64, keep_ms: i64) -> std::io::Result<()> {
    let mut all = programs_ran(dir);
    all.retain(|_, at_ms| now_ms.saturating_sub(*at_ms) < keep_ms);
    all.insert(job_id, now_ms);
    write(dir, PROGRAMS, &serde_json::to_vec(&all)?)
}

/// When the programs of each job ran the last time, also before a restart.
pub fn programs_ran(dir: &Path) -> HashMap<i64, i64> {
    fs::read(dir.join(PROGRAMS))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

const AFTER: &str = "after.json";

/// The program after a backup that has not yet ended well: what the program before has stopped has
/// to start again, also after a crash or a power cut.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Owed {
    pub program: String,
    pub job: String,
    /// How the backup ended, when the program ran after it and failed.
    #[serde(default)]
    pub result: Option<RunState>,
    /// The program is not there any more: nothing is left to run, only to tell.
    #[serde(default)]
    pub gone: bool,
}

impl Owed {
    pub fn new(program: &str, job: &str) -> Self {
        Self {
            program: program.to_owned(),
            job: job.to_owned(),
            result: None,
            gone: false,
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.program == other.program && self.job == other.job
    }
}

/// One entry for each program and job: what one of them leaves owed, another never strikes off.
pub fn owe(dir: &Path, entry: &Owed) -> std::io::Result<()> {
    let mut all = owed(dir);
    all.retain(|other| !other.same(entry));
    all.push(entry.clone());
    write(dir, AFTER, &serde_json::to_vec(&all)?)
}

pub fn owed(dir: &Path) -> Vec<Owed> {
    fs::read(dir.join(AFTER))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// Whether there is a program to run: one that is gone is only still to be told.
pub fn to_run(dir: &Path) -> bool {
    owed(dir).iter().any(|entry| !entry.gone)
}

/// Whether this one has just run after its backup and failed.
pub fn failed_after(dir: &Path, program: &str, job: &str) -> bool {
    let entry = Owed::new(program, job);
    owed(dir)
        .iter()
        .any(|other| other.same(&entry) && other.result.is_some())
}

pub fn paid(dir: &Path, entry: &Owed) -> std::io::Result<()> {
    let mut all = owed(dir);
    all.retain(|other| !other.same(entry));
    if all.is_empty() {
        return match fs::remove_file(dir.join(AFTER)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    write(dir, AFTER, &serde_json::to_vec(&all)?)
}

fn write(dir: &Path, name: &str, text: &[u8]) -> std::io::Result<()> {
    let path = dir.join(name);
    let temporary = path.with_added_extension("tmp");
    let _ = fs::remove_file(&temporary);
    write_private(&temporary, text).and_then(|()| fs::rename(&temporary, &path))
}

/// The order an earlier agent was at, and its run.
pub fn load(dir: &Path, origin: &str) -> Option<(Order, Option<i64>)> {
    let text = fs::read(dir.join(FILE)).ok()?;
    let stored: Stored = serde_json::from_slice(&text).ok()?;
    let order = stored.order();
    (stored.origin == origin).then_some((order, stored.run_id))
}
