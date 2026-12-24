//! The note of the backup that runs, so it goes on after a restart of the agent, of the computer or
//! after an update.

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

/// Complete or as it was before.
pub fn save(dir: &Path, origin: &str, order: &Order, run_id: Option<i64>) -> std::io::Result<()> {
    let text = serde_json::to_vec(&Stored {
        origin: origin.to_owned(),
        job_id: order.job_id,
        kind: order.kind,
        trigger: order.trigger,
        until: order.until,
        after: order.after,
        broken: order.broken,
        hand: order.hand,
        run_id,
    })?;
    write(dir, FILE, &text)
}

pub fn clear(dir: &Path) {
    let _ = fs::remove_file(dir.join(FILE));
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
    let order = Order {
        job_id: stored.job_id,
        kind: stored.kind,
        trigger: stored.trigger,
        until: stored.until,
        after: stored.after,
        broken: stored.broken,
        hand: stored.hand,
    };
    (stored.origin == origin).then_some((order, stored.run_id))
}
