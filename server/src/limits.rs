//! Keeps single clients from taking every connection: so many per address, and none that reads
//! its answer or sends its body so slowly that it holds a place for others.

use std::collections::HashMap;
use std::future::Future as _;
use std::io;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{ready, Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

use crate::attempts::network;

/// Open connections per address.
pub struct Peers {
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
    limit: usize,
}

/// Gives its place back when dropped.
pub struct Place {
    open: Arc<Mutex<HashMap<IpAddr, usize>>>,
    address: IpAddr,
}

impl Peers {
    pub fn new(limit: usize) -> Self {
        Self {
            open: Arc::default(),
            limit,
        }
    }

    pub fn take(&self, address: IpAddr) -> Option<Place> {
        let address = network(address);
        let mut open = locked(&self.open);
        let count = open.entry(address).or_default();
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(Place {
            open: self.open.clone(),
            address,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut open = locked(&self.open);
        if let Some(count) = open.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.address);
            }
        }
    }
}

fn locked(open: &Mutex<HashMap<IpAddr, usize>>) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
    // Counting leaves nothing half done.
    open.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How slow a client may be. Every place it holds (a connection, memory for a body or an answer)
/// is one another client waits for.
#[derive(Debug, Clone, Copy)]
pub struct Paces {
    /// How long a client may keep the server waiting in all, beyond what its bytes earn back.
    pub patience: Duration,
    /// Bytes per second a client has to take of its answers.
    pub answers: u64,
    /// Bytes per second a device has to send of a body. Low: it sends several at once, maybe over
    /// a slow line.
    pub uploads: u64,
    /// Bytes per second of a body that holds the one place for large ones.
    pub large_uploads: u64,
}

impl Default for Paces {
    fn default() -> Self {
        Self {
            patience: Duration::from_secs(30),
            // 128 kbit/s.
            answers: 16 * 1024,
            // 32 kbit/s for each of the eight uploads an agent makes at once.
            uploads: 4 * 1024,
            // 512 kbit/s: a page above 8 MiB is rare, and while it comes no other device can send
            // one.
            large_uploads: 64 * 1024,
        }
    }
}

/// Bodies above this need the one place for large ones and come at [`Paces::large_uploads`].
pub const LARGE_BODY_BYTES: u64 = 8 * 1024 * 1024;
const LARGE_BODY_SECONDS: u64 = 5 * 60;
/// The least time a body or an answer gets, however small.
pub const MIN_TRANSFER_TIME: Duration = Duration::from_secs(10 * 60);

impl Paces {
    /// The rate a body of `bytes` has to come at. An agent gives a request up after five minutes, so
    /// a large one that would take longer only keeps the others waiting.
    pub fn upload_rate(&self, bytes: u64) -> u64 {
        match bytes > LARGE_BODY_BYTES {
            true => self.large_uploads.max(bytes / LARGE_BODY_SECONDS),
            false => self.uploads,
        }
    }

    /// How long a body of `bytes` may take in all: never less than a client at the pace needs.
    pub fn upload_time(&self, bytes: u64) -> Duration {
        self.time_for(bytes, self.upload_rate(bytes))
    }

    /// How long an answer of `bytes` may take to go out.
    pub fn answer_time(&self, bytes: u64) -> Duration {
        self.time_for(bytes, self.answers)
    }

    fn time_for(&self, bytes: u64, rate: u64) -> Duration {
        let at_pace = Duration::from_secs(bytes.div_ceil(rate.max(1)));
        MIN_TRANSFER_TIME.max(at_pace.saturating_add(self.patience))
    }
}

/// A budget of waiting: it starts at `patience`, drains while the server waits for the client,
/// and every byte the client moves earns back `1 / rate` of a second, never above `patience`. A
/// client below the rate runs out of it, however it spreads its bytes; one that is fast only
/// sometimes does not.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    patience: Duration,
    /// Bytes per second.
    rate: u64,
    left: Duration,
}

impl Pace {
    pub fn new(patience: Duration, rate: u64) -> Self {
        Self {
            patience,
            rate: rate.max(1),
            left: patience,
        }
    }

    /// How long the server may wait for the client from now on.
    pub fn left(&self) -> Duration {
        self.left
    }

    /// The client kept the server waiting for `waited`, then moved `bytes`.
    pub fn moved(&mut self, waited: Duration, bytes: usize) {
        let earned_ns = (bytes as u128 * 1_000_000_000) / u128::from(self.rate);
        let earned = Duration::from_nanos(u64::try_from(earned_ns).unwrap_or(u64::MAX));
        self.left = self
            .left
            .saturating_sub(waited)
            .saturating_add(earned)
            .min(self.patience);
    }
}

/// A stream whose writes fail once the other side takes its answers slower than the pace allows,
/// or nothing at all.
pub struct WriteDeadline<S> {
    stream: S,
    pace: Pace,
    /// Since when a write waits for the other side, and until when it may.
    waiting: Option<(Instant, Pin<Box<Sleep>>)>,
}

impl<S> WriteDeadline<S> {
    pub fn new(stream: S, pace: Pace) -> Self {
        Self {
            stream,
            pace,
            waiting: None,
        }
    }

    fn check<T>(
        &mut self,
        context: &mut Context<'_>,
        written: Poll<io::Result<T>>,
        bytes: impl Fn(&T) -> usize,
    ) -> Poll<io::Result<T>> {
        if let Poll::Ready(result) = written {
            let waited = self
                .waiting
                .take()
                .map_or(Duration::ZERO, |(since, _)| since.elapsed());
            let moved = result.as_ref().map_or(0, bytes);
            self.pace.moved(waited, moved);
            return Poll::Ready(result);
        }
        let left = self.pace.left();
        let (_, waiting) = self
            .waiting
            .get_or_insert_with(|| (Instant::now(), Box::pin(tokio::time::sleep(left))));
        ready!(waiting.as_mut().poll(context));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for WriteDeadline<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for WriteDeadline<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.check(context, written, |count| *count)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let flushed = Pin::new(&mut self.stream).poll_flush(context);
        self.check(context, flushed, |()| 0)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let closed = Pin::new(&mut self.stream).poll_shutdown(context);
        self.check(context, closed, |()| 0)
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    #[test]
    fn places_are_limited_per_address_and_come_back() {
        let peers = Peers::new(2);
        let (one, other) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        let first = peers.take(one).unwrap();
        let _second = peers.take(one).unwrap();
        assert!(peers.take(one).is_none());
        assert!(peers.take(other).is_some());
        drop(first);
        assert!(peers.take(one).is_some());
    }

    /// A client at exactly the pace is never cut off by the time limit.
    #[test]
    fn the_time_limits_fit_the_paces() {
        let paces = Paces::default();
        let mib = 1024 * 1024;
        assert_eq!(paces.upload_time(mib), MIN_TRANSFER_TIME);
        // 8 MiB at 4 KiB/s, 9 and 64 MiB within five minutes, 64 MiB at 16 KiB/s.
        assert_eq!(paces.upload_time(8 * mib), Duration::from_secs(2048 + 30));
        assert_eq!(paces.upload_time(9 * mib), MIN_TRANSFER_TIME);
        assert_eq!(paces.upload_time(64 * mib), MIN_TRANSFER_TIME);
        assert_eq!(paces.upload_rate(9 * mib), 64 * 1024);
        assert_eq!(paces.upload_rate(60 * mib), 60 * mib / 300);
        assert_eq!(paces.answer_time(64 * mib), Duration::from_secs(4096 + 30));
        assert_eq!(paces.answer_time(0), MIN_TRANSFER_TIME);
    }

    #[test]
    fn bytes_earn_back_time_up_to_the_patience() {
        let second = Duration::from_secs(1);
        let mut pace = Pace::new(10 * second, 100);
        pace.moved(4 * second, 100);
        assert_eq!(pace.left(), 7 * second);
        pace.moved(Duration::ZERO, 1_000_000);
        assert_eq!(pace.left(), 10 * second);
        pace.moved(30 * second, 0);
        assert_eq!(pace.left(), Duration::ZERO);
    }

    /// Reads `rounds` times `piece` bytes, one round every `every`.
    fn reader(
        mut theirs: tokio::io::DuplexStream,
        rounds: usize,
        piece: usize,
        every: Duration,
    ) -> tokio::task::JoinHandle<tokio::io::DuplexStream> {
        tokio::spawn(async move {
            let mut buffer = vec![0; piece];
            for _ in 0..rounds {
                tokio::time::sleep(every).await;
                theirs.read_exact(&mut buffer).await.unwrap();
            }
            theirs
        })
    }

    #[tokio::test]
    async fn whoever_stops_reading_is_cut_off_and_a_slow_reader_is_not() {
        let patience = Duration::from_millis(400);
        let (ours, theirs) = tokio::io::duplex(10);
        // 125 bytes per second, a little more than the pace asks.
        let slow = reader(theirs, 6, 10, patience / 5);
        let mut stream = WriteDeadline::new(ours, Pace::new(patience, 100));
        stream.write_all(&[0; 60]).await.unwrap();
        let _theirs = slow.await.unwrap();
        let error = stream.write_all(&[0; 60]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    /// One that takes a byte now and then, always before the patience runs out, is cut off all the
    /// same: it would hold its places for ever.
    #[tokio::test]
    async fn a_reader_below_the_pace_is_cut_off() {
        let patience = Duration::from_millis(400);
        let (ours, theirs) = tokio::io::duplex(1);
        // 10 bytes per second, a tenth of the pace.
        let _trickle = reader(theirs, 1000, 1, Duration::from_millis(100));
        let mut stream = WriteDeadline::new(ours, Pace::new(patience, 100));
        let begin = Instant::now();
        let error = stream.write_all(&[0; 1000]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        // About 400 ms for the patience, and what the bytes on the way earned back.
        assert!(
            begin.elapsed() < Duration::from_secs(2),
            "{:?}",
            begin.elapsed()
        );
    }
}
