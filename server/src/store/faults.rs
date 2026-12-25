//! Only with the feature `faults`, for tests: writes below a folder fail part way as on a full disk,
//! or it takes no more of them, and the database can be made full. A real full disk would take the
//! test machine's other work down with it. And a store can be held up between two of its steps.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

use super::{Store, StoreError};

/// Folders, each with the bytes a file below it gets before the disk is full. Keyed by folder, so
/// tests that run at the same time do not meet.
static FULL: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());

fn full() -> MutexGuard<'static, Vec<(PathBuf, usize)>> {
    FULL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every file written below `folder` from now on gets `room` bytes, then the disk is full.
pub fn fill_disk(folder: &Path, room: usize) {
    let mut full = full();
    full.retain(|(other, _)| other != folder);
    full.push((folder.to_owned(), room));
}

/// Writes below `folder` work again.
pub fn free_disk(folder: &Path) {
    full().retain(|(other, _)| other != folder);
}

/// How many bytes `path` gets, if its disk is to be full.
pub(super) fn room(path: &Path) -> Option<usize> {
    full()
        .iter()
        .find(|(folder, _)| path.starts_with(folder))
        .map(|(_, room)| *room)
}

/// Folders whose disk takes no more files, however many bytes are free.
static NO_FILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Whether the disk of `folder` still takes files.
pub fn take_files(folder: &Path, takes: bool) {
    let mut lacking = NO_FILES.lock().unwrap_or_else(PoisonError::into_inner);
    lacking.retain(|other| other != folder);
    if !takes {
        lacking.push(folder.to_owned());
    }
}

pub(super) fn lacks_files(folder: &Path) -> bool {
    let lacking = NO_FILES.lock().unwrap_or_else(PoisonError::into_inner);
    lacking.iter().any(|other| folder.starts_with(other))
}

/// Where a store can be held up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// A run ends: its manifest is written, the database does not know yet.
    Written,
    /// A run was told by the database which chunks its device has sent, and holds none of them yet.
    Asked,
    /// Whoever looks for backups that only manifests know has their names, and has read none yet.
    Listed,
    /// A sweep has taken in what only manifests knew.
    Adopted,
    /// The second copy looks for what nobody needs any more.
    CopyCleans,
    /// The second copy has read what the manifests name that only it still has.
    CopyRead,
}

struct Stop {
    folder: PathBuf,
    point: Point,
    reached: oneshot::Sender<()>,
    go_on: oneshot::Receiver<bool>,
}

static STOPS: Mutex<Vec<Stop>> = Mutex::new(Vec::new());

/// A store that is to be held up once.
pub struct HeldUp {
    reached: oneshot::Receiver<()>,
    go_on: oneshot::Sender<bool>,
}

/// The next time the store in the data folder `folder` comes to `point`, it waits there.
pub fn hold_up(folder: &Path, point: Point) -> HeldUp {
    let ((reached, was_reached), (go_on, may_go_on)) = (oneshot::channel(), oneshot::channel());
    let mut stops = STOPS.lock().unwrap_or_else(PoisonError::into_inner);
    stops.push(Stop {
        folder: folder.to_owned(),
        point,
        reached,
        go_on: may_go_on,
    });
    HeldUp {
        reached: was_reached,
        go_on,
    }
}

impl HeldUp {
    /// Waits until the store is there.
    pub async fn reached(&mut self) {
        let _ = (&mut self.reached).await;
    }

    /// With an error, or as if nothing had been.
    pub fn go_on(self, fails: bool) {
        let _ = self.go_on.send(fails);
    }
}

impl Store {
    pub(crate) async fn reach(&self, point: Point) -> Result<(), StoreError> {
        reach(self.manifests.root(), point).await
    }
}

pub(super) async fn reach(folder: &Path, point: Point) -> Result<(), StoreError> {
    let stop = {
        let mut stops = STOPS.lock().unwrap_or_else(PoisonError::into_inner);
        let here = |stop: &Stop| stop.point == point && folder.starts_with(&stop.folder);
        stops.iter().position(here).map(|at| stops.swap_remove(at))
    };
    let Some(stop) = stop else { return Ok(()) };
    let _ = stop.reached.send(());
    match stop.go_on.await {
        Ok(true) => Err(StoreError::Database(sqlx::Error::PoolTimedOut)),
        _ => Ok(()),
    }
}
