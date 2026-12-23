//! Holds back what backups send, when the admin limits the device (ADR 0006). Chunks are not slowed
//! down while they are sent but begin one after the other, each one the time the last took at the
//! rate, so the average stays below the limit.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::control::{Control, Halt};

/// How long one wait lasts before the rate is looked at again, so a lifted limit counts at once.
const STEP: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Pace {
    /// KiB per second; 0 for no limit.
    rate: AtomicU32,
    /// When the next chunk may begin.
    next: Mutex<Option<Instant>>,
}

impl Pace {
    pub fn set(&self, kib_per_second: Option<u32>) {
        let rate = kib_per_second.unwrap_or(0);
        if self.rate.swap(rate, Relaxed) != rate {
            *self.next.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// When `bytes` may begin to go out, and the time for them booked.
    fn book(&self, bytes: usize, now: Instant) -> Instant {
        let rate = self.rate.load(Relaxed);
        if rate == 0 {
            return now;
        }
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let start = next.map_or(now, |next| next.max(now));
        let seconds = bytes as f64 / (f64::from(rate) * 1024.0);
        *next = Some(start + Duration::from_secs_f64(seconds));
        start
    }

    /// Until `bytes` may be sent.
    pub async fn wait(&self, bytes: usize, control: &Control) -> Result<(), Halt> {
        let start = self.book(bytes, Instant::now());
        loop {
            let left = start.saturating_duration_since(Instant::now());
            if left.is_zero() || self.rate.load(Relaxed) == 0 {
                return Ok(());
            }
            tokio::select! {
                () = tokio::time::sleep(left.min(STEP)) => {}
                reason = control.wait() => return Err(reason),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_begin_one_after_the_other_at_the_rate() {
        let pace = Pace::default();
        let now = Instant::now();
        assert_eq!(pace.book(1 << 20, now), now, "no limit");
        assert_eq!(pace.book(1 << 20, now), now);
        pace.set(Some(512));
        assert_eq!(pace.book(1 << 20, now), now);
        assert_eq!(pace.book(1 << 20, now), now + Duration::from_secs(2));
        assert_eq!(pace.book(1, now), now + Duration::from_secs(4));
        // A pause is not saved up.
        let later = now + Duration::from_secs(60);
        assert_eq!(pace.book(1 << 20, later), later);
        pace.set(None);
        assert_eq!(pace.book(1 << 20, later), later);
    }

    #[tokio::test]
    async fn a_wait_ends_with_the_run() {
        let pace = Pace::default();
        pace.set(Some(64));
        let control = Control::idle();
        pace.wait(64 << 20, &control).await.unwrap();
        control.halt(Halt::Cancelled);
        assert_eq!(pace.wait(1, &control).await, Err(Halt::Cancelled));
    }
}
