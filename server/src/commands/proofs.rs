//! What a device has shown of the files of a trial: only what it still has as it was backed up is given
//! to it in plain (`hangar_backup_protocol::proof`). In memory only: after a restart nothing is shown
//! any more, and the trial begins anew.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::Action;
use hangar_backup_protocol::proof::{
    FileProof, FileToProve, Nonce, Proof, ProofAnswer, ProofRequest, ProofState, Prover, Taken,
};
use hangar_backup_protocol::{Entry, EntryKind};

use super::Commands;
use crate::jobs::JobsError;
use crate::person::Person;
use crate::restores::RestoreError;
use crate::store::{ObjectError, Store, StoreError};

/// So long one request reads. The agent asks again, and it goes on where it was: no proxy or client
/// waits for the whole of a large file on a slow disk.
const READ_AT_ONCE: Duration = Duration::from_secs(15);

/// The files of all open trials.
#[derive(Default)]
pub(super) struct Proofs(Mutex<HashMap<i64, Arc<Trial>>>);

struct Trial {
    nonce: Nonce,
    files: Vec<Candidate>,
    verdicts: Mutex<Vec<Option<Verdict>>>,
    /// The one file that is being compared. Whoever holds this reads; the same device cannot have the
    /// server read for it many times over.
    reading: tokio::sync::Mutex<Option<Reading>>,
}

struct Candidate {
    path: String,
    /// `None` when the list that names it is damaged.
    entry: Option<Entry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Proven,
    Refused,
    /// The server cannot read it itself any more, whatever the device has.
    Damaged,
}

struct Reading {
    file: usize,
    /// The first answer for a file is the one that counts.
    given: Proof,
    /// Chunks read so far.
    read: usize,
    prover: Prover,
}

/// How the files of a trial stood when it ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Shown {
    pub proven: u64,
    pub damaged: u64,
}

impl Proofs {
    fn open(&self) -> MutexGuard<'_, HashMap<i64, Arc<Trial>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of(&self, command: i64) -> Option<Arc<Trial>> {
        self.open().get(&command).cloned()
    }

    pub(super) fn shown(&self, command: i64) -> Shown {
        self.of(command).map_or_else(Shown::default, |trial| {
            let verdicts = trial.verdicts();
            let count = |of| {
                verdicts
                    .iter()
                    .filter(|verdict| **verdict == Some(of))
                    .count() as u64
            };
            Shown {
                proven: count(Verdict::Proven),
                damaged: count(Verdict::Damaged),
            }
        })
    }

    /// The entries the device may read, with their chunks.
    pub(super) fn proven(&self, command: i64) -> Vec<Entry> {
        let Some(trial) = self.of(command) else {
            return Vec::new();
        };
        let verdicts = trial.verdicts();
        let proven = trial.files.iter().zip(verdicts.iter());
        proven
            .filter(|(_, verdict)| **verdict == Some(Verdict::Proven))
            .filter_map(|(file, _)| file.entry.clone())
            .collect()
    }

    pub(super) fn forget(&self, command: i64) {
        self.open().remove(&command);
    }

    /// Those whose command went together with its device.
    pub(super) fn keep_only(&self, open: &[i64]) {
        self.open().retain(|command, _| open.contains(command));
    }
}

impl Trial {
    fn verdicts(&self) -> MutexGuard<'_, Vec<Option<Verdict>>> {
        self.verdicts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn taken(&self) -> Taken {
        let mut taken = Taken::default();
        for (file, verdict) in self.files.iter().zip(self.verdicts().iter()) {
            if *verdict == Some(Verdict::Proven) {
                taken.add(file.size());
            }
        }
        taken
    }

    fn settle(&self, file: usize, verdict: Verdict) {
        if let Some(slot) = self.verdicts().get_mut(file) {
            *slot = Some(verdict);
        }
    }

    fn answer(&self, state: ProofState) -> ProofAnswer {
        ProofAnswer {
            state,
            enough: self.taken().is_enough(),
        }
    }
}

impl Candidate {
    fn size(&self) -> u64 {
        match self.entry.as_ref().map(|entry| &entry.kind) {
            Some(EntryKind::File { size, .. }) => *size,
            _ => 0,
        }
    }
}

impl Commands {
    /// What a trial asks the device to show. The same for one order however often it is asked.
    pub async fn proof_request(
        &self,
        store: &Store,
        device: i64,
        command: i64,
    ) -> Result<ProofRequest, RestoreError> {
        let (snapshot, paths) = self.open_trial(device, command).await?;
        let trial = match self.proofs.of(command) {
            Some(trial) => trial,
            None => {
                let made = Arc::new(draw(store, snapshot, paths).await?);
                self.proofs.open().entry(command).or_insert(made).clone()
            }
        };
        let files = trial.files.iter().filter(|file| file.entry.is_some());
        Ok(ProofRequest {
            nonce: trial.nonce,
            files: files
                .map(|file| FileToProve {
                    path: file.path.clone(),
                    size: file.size(),
                })
                .collect(),
        })
    }

    /// Compares what the device says of one of these files with what is stored.
    pub async fn check_proof(
        &self,
        store: &Store,
        device: i64,
        command: i64,
        given: &FileProof,
    ) -> Result<ProofAnswer, RestoreError> {
        self.open_trial(device, command).await?;
        // Gone with a restart: the agent leaves the order and gets it again.
        let trial = self.proofs.of(command).ok_or(JobsError::Over)?;
        let at = trial.files.iter().position(|file| file.path == given.path);
        let at = at.ok_or(RestoreError::NotIncluded)?;
        let Some(EntryKind::File { size, chunks }) =
            trial.files[at].entry.as_ref().map(|entry| &entry.kind)
        else {
            return Err(RestoreError::NotIncluded);
        };
        let mut reading = trial.reading.lock().await;
        // Not in the `match`: it would hold the lock, which the answer takes as well.
        let known = trial.verdicts()[at];
        match known {
            Some(Verdict::Proven) => return Ok(trial.answer(ProofState::Proven)),
            Some(_) => return Ok(trial.answer(ProofState::Refused)),
            None => {}
        }
        if !trial.taken().has_room_for(*size) {
            return Ok(trial.answer(ProofState::Refused));
        }
        if reading.as_ref().is_none_or(|reading| reading.file != at) {
            *reading = Some(Reading {
                file: at,
                given: given.proof,
                read: 0,
                prover: Prover::new(&trial.nonce, &given.path, *size),
            });
        }
        let Some(open) = reading.as_mut() else {
            return Err(JobsError::Over.into());
        };
        let begun = Instant::now();
        while let Some(chunk) = chunks.get(open.read) {
            if begun.elapsed() >= READ_AT_ONCE {
                return Ok(trial.answer(ProofState::Checking));
            }
            match store.chunk_for(device, chunk.id).await {
                Ok(content) => open.prover.update(&content),
                Err(error) if error.is_damage() => {
                    eprintln!("error: trying out a restore: {error}");
                    *reading = None;
                    trial.settle(at, Verdict::Damaged);
                    return Ok(trial.answer(ProofState::Refused));
                }
                Err(error) => return Err(error.into()),
            }
            open.read += 1;
        }
        let is_the_same = open.prover.clone().finish() == open.given;
        *reading = None;
        let (verdict, state) = match is_the_same {
            true => (Verdict::Proven, ProofState::Proven),
            false => (Verdict::Refused, ProofState::Refused),
        };
        trial.settle(at, verdict);
        Ok(trial.answer(state))
    }

    /// The snapshot and the files of a trial this device has not answered.
    async fn open_trial(&self, device: i64, command: i64) -> Result<(i64, Vec<String>), JobsError> {
        match self.open_action(device, command).await? {
            Action::TryRestore {
                snapshot_id, paths, ..
            } => Ok((snapshot_id, paths)),
            _ => Err(JobsError::Over),
        }
    }
}

async fn draw(store: &Store, snapshot: i64, paths: Vec<String>) -> Result<Trial, StoreError> {
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| ObjectError::Random)?;
    let mut files = Vec::with_capacity(paths.len());
    let mut verdicts = Vec::with_capacity(paths.len());
    for path in paths {
        let entry = match store.entry(Person::Admin, snapshot, &path).await {
            Ok(entry) => Some(entry),
            Err(error) if error.is_damage() => {
                eprintln!("error: trying out a restore: {error}");
                None
            }
            Err(error) => return Err(error),
        };
        let is_file = |entry: &Entry| matches!(entry.kind, EntryKind::File { .. });
        verdicts.push(match &entry {
            None => Some(Verdict::Damaged),
            Some(entry) if is_file(entry) => None,
            Some(_) => Some(Verdict::Refused),
        });
        files.push(Candidate { path, entry });
    }
    Ok(Trial {
        nonce: Nonce::from_bytes(nonce),
        files,
        verdicts: Mutex::new(verdicts),
        reading: tokio::sync::Mutex::default(),
    })
}
