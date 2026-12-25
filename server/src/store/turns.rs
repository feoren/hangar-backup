//! Who may work on the disk next.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::error::StoreError;
use super::Store;
use hangar_backup_protocol::MIN_CHUNK_BYTES;

/// So no device keeps the others waiting.
pub(super) const MAX_WORK_PER_DEVICE: usize = 2;
/// Small chunks written at the same time, altogether and for one device. Such a write mostly
/// waits for the disk, which takes many of these waits together; in turns of the other work, a
/// backup of many small files would go one or two files at a time.
pub(super) const MAX_SMALL_WRITES: usize = 32;
pub(super) const MAX_SMALL_WRITES_PER_DEVICE: usize = 16;

/// Who may go on: first among a device's own requests, then among all.
pub(super) struct Turns {
    all: Arc<Semaphore>,
    devices: Mutex<HashMap<i64, Arc<Semaphore>>>,
    each: usize,
}

impl Turns {
    pub(super) fn new(all: Arc<Semaphore>, each: usize) -> Self {
        Self {
            all,
            devices: Mutex::default(),
            each,
        }
    }

    async fn take(&self, device: i64) -> Result<[OwnedSemaphorePermit; 2], StoreError> {
        let own = self
            .devices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(device)
            .or_insert_with(|| Arc::new(Semaphore::new(self.each)))
            .clone();
        let stopping = |_| StoreError::Stopping;
        let own = own.acquire_owned().await.map_err(stopping)?;
        let all = self.all.clone().acquire_owned().await.map_err(stopping)?;
        Ok([own, all])
    }
}

impl Store {
    /// Files and encryption would hold up every other request on the async threads. The permit
    /// goes along: the work goes on when its request is dropped.
    pub(super) async fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let permit = self.work.clone().acquire_owned().await;
        let permit = permit.map_err(|_| StoreError::Stopping)?;
        blocking(move || {
            let _permit = permit;
            work()
        })
        .await
    }

    /// A device's turn to work: first among its own requests, then among all. Covers the
    /// database as well, where a long list of chunks takes its time.
    pub(super) async fn turn(&self, device: i64) -> Result<[OwnedSemaphorePermit; 2], StoreError> {
        self.turns.take(device).await
    }

    /// The turn to write a chunk of so many plain bytes. A small one has turns of its own, see
    /// [`MAX_SMALL_WRITES`]; a large one takes work to compress and memory, as everything else.
    pub(super) async fn write_turn(
        &self,
        device: i64,
        bytes: u32,
    ) -> Result<[OwnedSemaphorePermit; 2], StoreError> {
        match bytes <= MIN_CHUNK_BYTES {
            true => self.small_turns.take(device).await,
            false => self.turns.take(device).await,
        }
    }
}

/// Counts a waiting run, also when its request is dropped while it waits.
pub(super) struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    pub(super) fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => Err(StoreError::Stopping),
    }
}
