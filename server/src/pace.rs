//! How fast the server goes through its own store in the background. Backups and restores come
//! first: while one is going on, this work takes only a small part of the time.

use std::time::Duration;

use tokio::sync::watch;

use crate::clock::now_ms;
use crate::store::{Store, StoreError};

/// Work is collected up to this much before a rest, so small objects do not each cost a question to
/// the database.
const PORTION: Duration = Duration::from_millis(100);
/// While a backup or restore is going on, the rest is this many times as long as the work: less
/// than a twentieth of the time, but never nothing, or a server with a backup at any time would
/// never get through.
const BUSY_REST: u32 = 20;

pub struct Pace<'a> {
    store: &'a Store,
    stopping: watch::Receiver<bool>,
    /// The rest while nothing else goes on, in times of the work.
    idle_rest: u32,
    worked: Duration,
}

impl<'a> Pace<'a> {
    /// Half of the time at most.
    pub fn slow(store: &'a Store, stopping: watch::Receiver<bool>) -> Self {
        Self {
            store,
            stopping,
            idle_rest: 1,
            worked: Duration::ZERO,
        }
    }

    /// As fast as it goes while nothing else goes on.
    pub fn quick(store: &'a Store, stopping: watch::Receiver<bool>) -> Self {
        Self {
            idle_rest: 0,
            ..Self::slow(store, stopping)
        }
    }

    /// Called after every piece of work. `false` when the server stops.
    pub async fn go_on(&mut self, took: Duration) -> Result<bool, StoreError> {
        self.worked += took;
        if self.worked < PORTION {
            return Ok(!*self.stopping.borrow());
        }
        let rest = match self.store.is_busy(now_ms()).await? {
            true => BUSY_REST,
            false => self.idle_rest,
        };
        let wait = std::mem::take(&mut self.worked) * rest;
        let stopped = tokio::time::timeout(wait, self.stopping.wait_for(|stop| *stop)).await;
        Ok(stopped.is_err())
    }
}
