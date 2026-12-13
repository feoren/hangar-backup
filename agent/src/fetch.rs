//! Chunks for a restore, asked for a few at a time ahead of the thread that writes them.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use bytes::Bytes;
use hangar_backup_protocol::{ChunkId, ChunkRef};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::api::{Api, ApiError};
use crate::control::Control;

/// Chunks on the way or waiting to be written, of up to 4 MiB each.
const AHEAD: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    /// The server has this piece no more, or not as it was. Others may well be fine.
    #[error("this part of the backup is damaged")]
    Damaged,
    #[error("{0}")]
    Api(ApiError),
}

impl From<ApiError> for FetchError {
    fn from(error: ApiError) -> Self {
        match error.status() {
            Some(410) => Self::Damaged,
            _ => Self::Api(error),
        }
    }
}

/// Goes through the chunks of one page of the file list, forwards only.
pub struct Fetcher {
    api: Api,
    control: Arc<Control>,
    handle: Handle,
    command: i64,
    page: u32,
    chunks: Vec<ChunkRef>,
    /// Asked for, from chunk `first` on.
    waiting: VecDeque<JoinHandle<Result<Bytes, ApiError>>>,
    first: usize,
}

impl Fetcher {
    pub fn new(api: Api, control: Arc<Control>, handle: Handle, command: i64) -> Self {
        Self {
            api,
            control,
            handle,
            command,
            page: 0,
            chunks: Vec::new(),
            waiting: VecDeque::new(),
            first: 0,
        }
    }

    pub fn turn_to(&mut self, page: u32, chunks: Vec<ChunkRef>) {
        self.skip_to(usize::MAX);
        self.page = page;
        self.chunks = chunks;
        self.first = 0;
    }

    fn skip_to(&mut self, index: usize) {
        while self.first < index {
            match self.waiting.pop_front() {
                Some(task) => task.abort(),
                None => {
                    self.first = index;
                    return;
                }
            }
            self.first += 1;
        }
    }

    fn ask(&self, id: ChunkId) -> JoinHandle<Result<Bytes, ApiError>> {
        let (api, control) = (self.api.clone(), self.control.clone());
        let (command, page) = (self.command, self.page);
        self.handle
            .spawn(async move { api.restore_chunk(command, page, id, &control).await })
    }

    /// The plain bytes of chunk `range.start`, checked. Asks for more up to `range.end`, which the
    /// caller is going to need as well.
    pub fn get(&mut self, range: Range<usize>) -> Result<Bytes, FetchError> {
        self.skip_to(range.start);
        let end = range.end.min(self.chunks.len());
        while self.waiting.len() < AHEAD && self.first + self.waiting.len() < end {
            let next = self.chunks[self.first + self.waiting.len()];
            self.waiting.push_back(self.ask(next.id));
        }
        let wanted = self.chunks.get(range.start).copied();
        let (Some(wanted), Some(task)) = (wanted, self.waiting.pop_front()) else {
            return Err(FetchError::Damaged);
        };
        self.first += 1;
        let bytes = self
            .handle
            .block_on(task)
            .map_err(|_| ApiError::Network("a download task failed".into()))??;
        // Whatever happened on the way: only the content that was backed up is written.
        if bytes.len() != wanted.len as usize || ChunkId::of(&bytes) != wanted.id {
            return Err(FetchError::Damaged);
        }
        Ok(bytes)
    }
}

impl Drop for Fetcher {
    fn drop(&mut self) {
        self.skip_to(usize::MAX);
    }
}
