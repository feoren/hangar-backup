//! Between the reading thread and the server: asks which chunks are missing, uploads them a few
//! at a time and sends a page of the file list only once every chunk of it is on the server.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use hangar_backup_protocol::agent::{EntryPage, MAX_CHUNK_QUERY};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::{ChunkId, Entry, MIN_CHUNK_BYTES};
use tokio::runtime::Handle;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinError, JoinSet};

use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::page::PageBuilder;
use crate::pause::Gate;
use crate::shared::Shared;
use crate::walk::{Sink, Stopped};

/// Entries and chunks waiting between the reader and the uploader.
pub const QUEUE_ITEMS: usize = 256;
/// Chunk data in flight at most, in KiB, so a run's memory does not depend on the file size.
pub const BUDGET_KIB: usize = 32 * 1024;
const MAX_UPLOADS: usize = 8;
/// More at once for small chunks, which spend their time waiting for the server's disk and not on
/// the line.
const MAX_SMALL_UPLOADS: usize = 16;
/// Chunks asked about in one request; fewer when the queue runs dry first.
const BATCH: usize = 64;
const _: () = assert!(BATCH <= MAX_CHUNK_QUERY);

pub enum Item {
    Chunk {
        id: ChunkId,
        data: Bytes,
        /// Gives the data's share of the budget back when dropped.
        _permit: OwnedSemaphorePermit,
    },
    Entry(Entry),
    /// A page of the block list of an image, after the chunks of its blocks. The uploader numbers it.
    Blocks(ImagePage),
}

/// The reading thread's end of the queue.
pub struct ChannelSink {
    pub tx: mpsc::Sender<Item>,
    pub budget: Arc<Semaphore>,
    pub handle: Handle,
    pub control: Arc<Control>,
}

impl ChannelSink {
    /// The block list of an image goes through the same queue as its chunks, so a page is sent only
    /// once every chunk it names is on the server.
    pub fn blocks(&mut self, page: ImagePage) -> Result<(), Stopped> {
        self.tx
            .blocking_send(Item::Blocks(page))
            .map_err(|_| Stopped)
    }
}

impl Sink for ChannelSink {
    fn entry(&mut self, entry: Entry) -> Result<(), Stopped> {
        self.tx
            .blocking_send(Item::Entry(entry))
            .map_err(|_| Stopped)
    }

    fn chunk(&mut self, id: ChunkId, data: Vec<u8>) -> Result<(), Stopped> {
        let kib = u32::try_from(data.len().div_ceil(1024).max(1)).map_err(|_| Stopped)?;
        let permit = loop {
            let acquire = self.budget.clone().acquire_many_owned(kib);
            match self
                .handle
                .block_on(tokio::time::timeout(Duration::from_millis(100), acquire))
            {
                Ok(Ok(permit)) => break permit,
                Ok(Err(_)) => return Err(Stopped),
                Err(_) if self.control.halted().is_some() => return Err(Stopped),
                Err(_) => {}
            }
        };
        self.tx
            .blocking_send(Item::Chunk {
                id,
                data: data.into(),
                _permit: permit,
            })
            .map_err(|_| Stopped)
    }
}

struct Pending {
    id: ChunkId,
    data: Bytes,
    permit: OwnedSemaphorePermit,
}

pub struct Uploader {
    pub api: Api,
    pub run_id: i64,
    pub shared: Arc<Shared>,
    pub control: Arc<Control>,
    gate: Arc<Gate>,
    uploads: JoinSet<Result<(), ApiError>>,
    pending: Vec<Pending>,
    page: PageBuilder,
    pages: u32,
}

impl Uploader {
    pub fn new(
        api: Api,
        run_id: i64,
        shared: Arc<Shared>,
        control: Arc<Control>,
        gate: Arc<Gate>,
    ) -> Self {
        Self {
            api,
            run_id,
            shared,
            control,
            gate,
            uploads: JoinSet::new(),
            pending: Vec::new(),
            page: PageBuilder::default(),
            pages: 0,
        }
    }

    /// Works through the queue until the reader has closed it; returns the number of pages sent.
    pub async fn drive(mut self, mut queue: mpsc::Receiver<Item>) -> Result<u32, ApiError> {
        loop {
            if let Some(reason) = self.control.halted() {
                return Err(ApiError::Halted(reason));
            }
            // Between two parts: what is read meanwhile fills the queue, and the reader waits.
            self.gate.pass(&self.control).await?;
            let item = match queue.try_recv() {
                Ok(item) => Some(item),
                Err(TryRecvError::Disconnected) => None,
                // Nothing more to batch: ask now, while the reader works on the next file.
                Err(TryRecvError::Empty) => {
                    self.resolve().await?;
                    self.next(&mut queue).await?
                }
            };
            match item {
                None => break,
                Some(Item::Chunk { id, data, _permit }) => {
                    self.pending.push(Pending {
                        id,
                        data,
                        permit: _permit,
                    });
                    if self.pending.len() >= BATCH {
                        self.resolve().await?;
                    }
                }
                Some(Item::Entry(entry)) => {
                    for page in self.page.push(entry) {
                        self.send_page(page).await?;
                    }
                }
                Some(Item::Blocks(page)) => self.send_blocks(page).await?,
            }
        }
        if let Some(page) = self.page.finish() {
            self.send_page(page).await?;
        }
        Ok(self.pages)
    }

    /// Waits for the next item, and notices a failed upload or a halt meanwhile.
    async fn next(&mut self, queue: &mut mpsc::Receiver<Item>) -> Result<Option<Item>, ApiError> {
        loop {
            tokio::select! {
                item = queue.recv() => return Ok(item),
                Some(joined) = self.uploads.join_next() => check(joined)?,
                reason = self.control.wait() => return Err(ApiError::Halted(reason)),
            }
        }
    }

    /// Asks which of the waiting chunks the server lacks and starts their uploads.
    async fn resolve(&mut self) -> Result<(), ApiError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(&mut self.pending);
        let ids = batch.iter().map(|chunk| chunk.id).collect();
        let missing: HashSet<ChunkId> = self
            .api
            .missing(self.run_id, ids, &self.control)
            .await?
            .ids
            .into_iter()
            .collect();
        for chunk in batch {
            if !missing.contains(&chunk.id) {
                continue;
            }
            self.gate.pass(&self.control).await?;
            let small = chunk.data.len() <= MIN_CHUNK_BYTES as usize;
            let limit = if small {
                MAX_SMALL_UPLOADS
            } else {
                MAX_UPLOADS
            };
            while self.uploads.len() >= limit {
                if let Some(joined) = self.uploads.join_next().await {
                    check(joined)?;
                }
            }
            let (api, control, shared, run_id) = (
                self.api.clone(),
                self.control.clone(),
                self.shared.clone(),
                self.run_id,
            );
            self.uploads.spawn(async move {
                let _permit = chunk.permit;
                let len = chunk.data.len() as u64;
                api.put_chunk(run_id, chunk.id, chunk.data, &control)
                    .await?;
                Shared::add(&shared.bytes_uploaded, len);
                Ok(())
            });
        }
        Ok(())
    }

    async fn send_blocks(&mut self, mut page: ImagePage) -> Result<(), ApiError> {
        self.settle().await?;
        page.page = self.pages;
        self.api
            .put_image_page(self.run_id, &page, &self.control)
            .await?;
        self.pages += 1;
        Ok(())
    }

    /// Every chunk asked about is on the server.
    async fn settle(&mut self) -> Result<(), ApiError> {
        self.resolve().await?;
        while let Some(joined) = self.uploads.join_next().await {
            check(joined)?;
        }
        Ok(())
    }

    async fn send_page(&mut self, entries: Vec<Entry>) -> Result<(), ApiError> {
        self.settle().await?;
        let page = EntryPage {
            page: self.pages,
            entries,
        };
        self.api.put_page(self.run_id, &page, &self.control).await?;
        self.pages += 1;
        Ok(())
    }
}

fn check(joined: Result<Result<(), ApiError>, JoinError>) -> Result<(), ApiError> {
    joined.map_err(|_| ApiError::Network("an upload task failed".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::watch;

    #[tokio::test(flavor = "multi_thread")]
    async fn no_more_than_the_budget_of_chunk_data_is_in_flight() {
        let (tx, mut queue) = mpsc::channel(QUEUE_ITEMS);
        let (_stop, shutdown) = watch::channel(false);
        let sink = ChannelSink {
            tx,
            budget: Arc::new(Semaphore::new(BUDGET_KIB)),
            handle: Handle::current(),
            control: Control::new(shutdown),
        };
        let producer = tokio::task::spawn_blocking(move || {
            let mut sink = sink;
            for i in 0..20u8 {
                sink.chunk(ChunkId::of(&[i]), vec![i; 4 * 1024 * 1024])
                    .unwrap();
            }
        });
        // Nobody takes the data off the queue: the reader stops at the budget.
        let full = BUDGET_KIB / 4096;
        let filled = tokio::time::timeout(Duration::from_secs(30), async {
            while queue.len() < full {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        filled.await.expect("the reader never used up the budget");
        // And it stays there.
        let watched = std::time::Instant::now();
        while watched.elapsed() < Duration::from_millis(300) {
            assert_eq!(queue.len(), full);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Whoever frees data lets it go on.
        for _ in 0..20 {
            drop(queue.recv().await.unwrap());
        }
        producer.await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_halt_ends_a_reader_that_waits_for_the_budget() {
        let (tx, queue) = mpsc::channel(QUEUE_ITEMS);
        let (_stop, shutdown) = watch::channel(false);
        let control = Control::new(shutdown);
        let sink = ChannelSink {
            tx,
            budget: Arc::new(Semaphore::new(BUDGET_KIB)),
            handle: Handle::current(),
            control: control.clone(),
        };
        let producer = tokio::task::spawn_blocking(move || {
            let mut sink = sink;
            (0..20u8).all(|i| {
                sink.chunk(ChunkId::of(&[i]), vec![i; 4 * 1024 * 1024])
                    .is_ok()
            })
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        control.halt(crate::control::Halt::Failed);
        assert!(!producer.await.unwrap());
        drop(queue);
    }
}
