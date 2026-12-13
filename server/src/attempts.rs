//! Limits guessing of passwords and codes: so many wrong ones per address, and so many from
//! everywhere together, in a window of time.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub const WINDOW_MS: i64 = 10 * 60 * 1000;
pub const PER_ADDRESS: u32 = 10;
/// Reached only by guessing from many addresses. It then keeps the admin out as well, but nobody
/// who is signed in already.
pub const ALTOGETHER: u32 = 200;

#[derive(Debug, Clone, Copy)]
struct Count {
    failed: u32,
    since_ms: i64,
}

impl Count {
    fn add(&mut self, now_ms: i64) {
        if self.is_over(now_ms) {
            *self = Self {
                failed: 0,
                since_ms: now_ms,
            };
        }
        self.failed += 1;
    }

    /// Also after the clock was set back, or nobody could sign in until it caught up.
    fn is_over(&self, now_ms: i64) -> bool {
        !(self.since_ms..self.since_ms + WINDOW_MS).contains(&now_ms)
    }

    /// Seconds to wait when the limit is reached.
    fn blocked(&self, limit: u32, now_ms: i64) -> Option<u64> {
        let left = self.since_ms + WINDOW_MS - now_ms;
        (self.failed >= limit && !self.is_over(now_ms))
            .then(|| u64::try_from(left / 1000).unwrap_or(0) + 1)
    }
}

/// `Err` holds the seconds to wait.
pub struct Attempts(Mutex<State>);

struct State {
    altogether: Count,
    /// At most [`ALTOGETHER`] addresses per window.
    addresses: HashMap<IpAddr, Count>,
}

impl Default for Attempts {
    fn default() -> Self {
        Self(Mutex::new(State {
            altogether: Count {
                failed: 0,
                since_ms: 0,
            },
            addresses: HashMap::new(),
        }))
    }
}

impl Attempts {
    fn state(&self) -> MutexGuard<'_, State> {
        // Counting leaves nothing half done.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts an attempt as failed before it is checked, so many at once do not slip through.
    pub fn begin(&self, address: IpAddr, now_ms: i64) -> Result<(), u64> {
        let mut state = self.state();
        let key = network(address);
        state.addresses.retain(|_, count| !count.is_over(now_ms));
        let own = state.addresses.get(&key);
        let blocked = own
            .and_then(|count| count.blocked(PER_ADDRESS, now_ms))
            .or_else(|| state.altogether.blocked(ALTOGETHER, now_ms));
        if let Some(seconds) = blocked {
            return Err(seconds);
        }
        state.altogether.add(now_ms);
        state
            .addresses
            .entry(key)
            .or_insert(Count {
                failed: 0,
                since_ms: now_ms,
            })
            .add(now_ms);
        Ok(())
    }

    /// The attempt never came to a check, or was for something else. Only itself is taken back:
    /// whoever guesses could otherwise wipe out the failures with a request that needs no secret.
    pub fn undo(&self, address: IpAddr) {
        let mut state = self.state();
        if let Some(count) = state.addresses.get_mut(&network(address)) {
            if count.failed > 0 {
                count.failed -= 1;
                state.altogether.failed = state.altogether.failed.saturating_sub(1);
            }
        }
    }

    /// The password or code was right: this address's earlier failures do not count any more.
    pub fn succeeded(&self, address: IpAddr) {
        let mut state = self.state();
        if let Some(count) = state.addresses.remove(&network(address)) {
            state.altogether.failed = state.altogether.failed.saturating_sub(count.failed);
        }
    }
}

/// One customer gets a whole /64 of IPv6 addresses.
pub fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => Ipv6Addr::from_bits(v6.to_bits() & !u128::from(u64::MAX)).into(),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn an_address_is_blocked_until_the_window_ends() {
        let attempts = Attempts::default();
        let (one, other) = (ip("10.0.0.1"), ip("10.0.0.2"));
        for _ in 0..PER_ADDRESS {
            attempts.begin(one, 1000).unwrap();
        }
        assert_eq!(attempts.begin(one, 1000), Err(601));
        assert_eq!(attempts.begin(ip("::ffff:10.0.0.1"), 1000), Err(601));
        attempts.begin(other, 1000).unwrap();
        attempts.begin(one, 1000 + WINDOW_MS).unwrap();
    }

    #[test]
    fn success_forgets_the_failures_of_that_address_only() {
        let attempts = Attempts::default();
        let (one, other) = (ip("10.0.0.1"), ip("10.0.0.2"));
        for _ in 0..PER_ADDRESS {
            attempts.begin(other, 0).unwrap();
        }
        for _ in 0..3 * ALTOGETHER {
            attempts.begin(one, 0).unwrap();
            attempts.succeeded(one);
        }
        assert!(attempts.begin(other, 0).is_err());
    }

    #[test]
    fn taking_back_one_attempt_keeps_the_others() {
        let attempts = Attempts::default();
        let one = ip("10.0.0.1");
        for _ in 1..PER_ADDRESS {
            attempts.begin(one, 0).unwrap();
        }
        for _ in 0..3 {
            attempts.begin(one, 0).unwrap();
            attempts.undo(one);
        }
        attempts.begin(one, 0).unwrap();
        assert!(attempts.begin(one, 0).is_err());
    }

    #[test]
    fn many_addresses_together_are_blocked_and_one_network_counts_as_one() {
        let attempts = Attempts::default();
        for n in 0..ALTOGETHER {
            attempts
                .begin(Ipv6Addr::new(1, 2, 3, n as u16, 0, 0, 0, 1).into(), 0)
                .unwrap();
        }
        assert!(attempts.begin(ip("10.0.0.1"), 0).is_err());
        let attempts = Attempts::default();
        for n in 0..PER_ADDRESS {
            attempts
                .begin(Ipv6Addr::new(1, 2, 3, 4, 0, 0, 0, n as u16).into(), 0)
                .unwrap();
        }
        assert!(attempts.begin(ip("1:2:3:4:ffff::"), 0).is_err());
    }

    #[test]
    fn a_clock_set_back_blocks_nobody() {
        let attempts = Attempts::default();
        for _ in 0..PER_ADDRESS {
            attempts.begin(ip("10.0.0.1"), 5 * WINDOW_MS).unwrap();
        }
        attempts.begin(ip("10.0.0.1"), WINDOW_MS).unwrap();
    }
}
