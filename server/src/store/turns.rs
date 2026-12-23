//! Who may work on the disk next.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::error::StoreError;
use super::Store;

/// So no device keeps the others waiting.
const MAX_WORK_PER_DEVICE: usize = 2;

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
        let own = self
            .device_work
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(device)
            .or_insert_with(|| Arc::new(Semaphore::new(MAX_WORK_PER_DEVICE)))
            .clone();
        let stopping = |_| StoreError::Stopping;
        let own = own.acquire_owned().await.map_err(stopping)?;
        let all = self.work.clone().acquire_owned().await.map_err(stopping)?;
        Ok([own, all])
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
