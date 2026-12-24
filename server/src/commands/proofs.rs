//! What a device has shown of the files of a trial: only what it still has as it was backed up is given
//! to it in plain (`hangar_backup_protocol::proof`). In memory only: after a restart nothing is shown
//! any more, and the trial begins anew.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::Action;
use hangar_backup_protocol::proof::{
    FileProof, FileToProve, Nonce, Proof, ProofAnswer, ProofRequest, ProofState, Prover,
    ReadTicket, Taken,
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
pub(super) struct Proofs {
    open: Mutex<HashMap<i64, Arc<Trial>>>,
    read_at_once: Duration,
}

impl Default for Proofs {
    fn default() -> Self {
        Self {
            open: Mutex::default(),
            read_at_once: READ_AT_ONCE,
        }
    }
}

struct Trial {
    nonce: Nonce,
    files: Vec<Candidate>,
    verdicts: Mutex<Vec<Option<Verdict>>>,
    /// How far each file is compared. Whoever holds this reads, one at a time, and every chunk is read
    /// once: the same device cannot have the server read for it many times over.
    reading: tokio::sync::Mutex<HashMap<usize, Reading>>,
}

struct Candidate {
    path: String,
    /// `None` when the list that names it is damaged.
    entry: Option<Entry>,
    /// Told only to whoever sends the right proof.
    ticket: ReadTicket,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// With the right proof, for whoever sends one again.
    Proven(Proof),
    Refused,
    /// The server cannot read it itself any more, whatever the device has.
    Damaged,
}

struct Reading {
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
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of(&self, command: i64) -> Option<Arc<Trial>> {
        self.open().get(&command).cloned()
    }

    pub(super) fn shown(&self, command: i64) -> Shown {
        self.of(command).map_or_else(Shown::default, |trial| {
            let verdicts = trial.verdicts();
            let count = |is: fn(&Verdict) -> bool| {
                let all = verdicts.iter().flatten();
                all.filter(|verdict| is(verdict)).count() as u64
            };
            Shown {
                proven: count(|verdict| matches!(verdict, Verdict::Proven(_))),
                damaged: count(|verdict| matches!(verdict, Verdict::Damaged)),
            }
        })
    }

    /// The entries that may be read with these tickets, with their chunks.
    pub(super) fn proven(&self, command: i64, tickets: &[ReadTicket]) -> Vec<Entry> {
        let Some(trial) = self.of(command) else {
            return Vec::new();
        };
        let verdicts = trial.verdicts();
        let proven = trial.files.iter().zip(verdicts.iter());
        proven
            .filter(|(_, verdict)| matches!(verdict, Some(Verdict::Proven(_))))
            // Every one is looked at, so the time does not tell which.
            .filter(|(file, _)| {
                let right = tickets.iter().filter(|ticket| **ticket == file.ticket);
                right.count() > 0
            })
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
            if matches!(verdict, Some(Verdict::Proven(_))) {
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
            ticket: None,
        }
    }

    /// What somebody hears who says `given` of a file with this verdict. That the file was shown
    /// before is no answer: whoever only has the key must not get its ticket.
    fn told(&self, file: usize, verdict: Verdict, given: Proof) -> ProofAnswer {
        match verdict {
            Verdict::Proven(right) if right == given => ProofAnswer {
                ticket: self.files.get(file).map(|file| file.ticket),
                ..self.answer(ProofState::Proven)
            },
            _ => self.answer(ProofState::Refused),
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
    /// How long one request compares, for tests. At least one chunk is read each time.
    #[doc(hidden)]
    pub fn set_read_at_once(&mut self, time: Duration) {
        self.proofs.read_at_once = time;
    }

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
        if let Some(verdict) = known {
            return Ok(trial.told(at, verdict, given.proof));
        }
        if !trial.taken().has_room_for(*size) {
            return Ok(trial.answer(ProofState::Refused));
        }
        let open = reading.entry(at).or_insert_with(|| Reading {
            given: given.proof,
            read: 0,
            prover: Prover::new(&trial.nonce, &given.path, *size),
        });
        let begun = Instant::now();
        while let Some(chunk) = chunks.get(open.read) {
            match store.chunk_for(device, chunk.id).await {
                Ok(content) => open.prover.update(&content),
                Err(error) if error.is_damage() => {
                    eprintln!("error: trying out a restore: {error}");
                    reading.remove(&at);
                    trial.settle(at, Verdict::Damaged);
                    return Ok(trial.answer(ProofState::Refused));
                }
                Err(error) => return Err(error.into()),
            }
            open.read += 1;
            if open.read < chunks.len() && begun.elapsed() >= self.proofs.read_at_once {
                return Ok(trial.answer(ProofState::Checking));
            }
        }
        let right = open.prover.clone().finish();
        let verdict = match right == open.given {
            true => Verdict::Proven(right),
            false => Verdict::Refused,
        };
        reading.remove(&at);
        trial.settle(at, verdict);
        // Not the first answer but this one: another client may have begun.
        Ok(trial.told(at, verdict, given.proof))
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

fn random() -> Result<[u8; 32], ObjectError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| ObjectError::Random)?;
    Ok(bytes)
}

async fn draw(store: &Store, snapshot: i64, paths: Vec<String>) -> Result<Trial, StoreError> {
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
        files.push(Candidate {
            path,
            entry,
            ticket: ReadTicket::from_bytes(random()?),
        });
    }
    Ok(Trial {
        nonce: Nonce::from_bytes(random()?),
        files,
        verdicts: Mutex::new(verdicts),
        reading: tokio::sync::Mutex::default(),
    })
}
