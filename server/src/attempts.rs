//! Limits guessing of passwords and codes: so many wrong ones per address, and so many from
//! everywhere together, in a window of time.
//!
//! A browser somebody signed in with before (see [`crate::browsers`]) counts on its own: behind
//! Docker Desktop or a router every client has the same address, and whoever guesses there must
//! not keep them out. Its failures count for its person and not for everywhere: a member can have as
//! many such browsers as they like and would keep the admin out with them. All browsers of one
//! person together have as many attempts as everywhere, so more cookies are not more guesses.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::person::Person;

pub const WINDOW_MS: i64 = 10 * 60 * 1000;
pub const PER_ADDRESS: u32 = 10;
/// As many as for an address: whoever has the cookie of a browser still has to know the password.
pub const PER_BROWSER: u32 = PER_ADDRESS;
/// Reached only by guessing from many addresses. It then keeps everybody out who comes without a
/// known browser, but nobody who is signed in already. The browsers of one person together have as
/// many.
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

/// The one behind an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guesser {
    Address(IpAddr),
    /// A browser this person signed in with before; only a cookie the server signed names one.
    Browser(Person, BrowserId),
}

pub type BrowserId = [u8; 16];

/// `Err` holds the seconds to wait.
pub struct Attempts(Mutex<State>);

struct State {
    altogether: Count,
    /// At most [`ALTOGETHER`] addresses per window.
    addresses: HashMap<IpAddr, Count>,
    /// Only those the server signed: nobody else can add any. At most [`ALTOGETHER`] of a person per
    /// window.
    browsers: HashMap<BrowserId, Count>,
    /// All browsers of a person together.
    people: HashMap<Person, Count>,
}

impl State {
    fn take_back(&mut self, person: Person, failed: u32) {
        if let Some(all) = self.people.get_mut(&person) {
            all.failed = all.failed.saturating_sub(failed);
        }
    }
}

impl Default for Attempts {
    fn default() -> Self {
        Self(Mutex::new(State {
            altogether: Count {
                failed: 0,
                since_ms: 0,
            },
            addresses: HashMap::new(),
            browsers: HashMap::new(),
            people: HashMap::new(),
        }))
    }
}

impl Attempts {
    fn state(&self) -> MutexGuard<'_, State> {
        // Counting leaves nothing half done.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts an attempt as failed before it is checked, so many at once do not slip through.
    pub fn begin(&self, guesser: Guesser, now_ms: i64) -> Result<(), u64> {
        let mut state = self.state();
        state.addresses.retain(|_, count| !count.is_over(now_ms));
        state.browsers.retain(|_, count| !count.is_over(now_ms));
        state.people.retain(|_, count| !count.is_over(now_ms));
        let fresh = Count {
            failed: 0,
            since_ms: now_ms,
        };
        match guesser {
            Guesser::Browser(person, browser) => {
                let own = state.browsers.get(&browser);
                let all = state.people.get(&person);
                let blocked = own
                    .and_then(|count| count.blocked(PER_BROWSER, now_ms))
                    .or_else(|| all.and_then(|count| count.blocked(ALTOGETHER, now_ms)));
                if let Some(seconds) = blocked {
                    return Err(seconds);
                }
                state.browsers.entry(browser).or_insert(fresh).add(now_ms);
                state.people.entry(person).or_insert(fresh).add(now_ms);
            }
            Guesser::Address(address) => {
                let key = network(address);
                let own = state.addresses.get(&key);
                let blocked = own
                    .and_then(|count| count.blocked(PER_ADDRESS, now_ms))
                    .or_else(|| state.altogether.blocked(ALTOGETHER, now_ms));
                if let Some(seconds) = blocked {
                    return Err(seconds);
                }
                state.altogether.add(now_ms);
                state.addresses.entry(key).or_insert(fresh).add(now_ms);
            }
        }
        Ok(())
    }

    /// The attempt never came to a check, or was for something else. Only itself is taken back:
    /// whoever guesses could otherwise wipe out the failures with a request that needs no secret.
    pub fn undo(&self, guesser: Guesser) {
        let mut state = self.state();
        match guesser {
            Guesser::Browser(person, browser) => {
                if let Some(count) = state.browsers.get_mut(&browser) {
                    if count.failed > 0 {
                        count.failed -= 1;
                        state.take_back(person, 1);
                    }
                }
            }
            Guesser::Address(address) => {
                if let Some(count) = state.addresses.get_mut(&network(address)) {
                    if count.failed > 0 {
                        count.failed -= 1;
                        state.altogether.failed = state.altogether.failed.saturating_sub(1);
                    }
                }
            }
        }
    }

    /// The password or code was right: the earlier failures of whoever sent it do not count any
    /// more.
    pub fn succeeded(&self, guesser: Guesser) {
        let mut state = self.state();
        match guesser {
            Guesser::Browser(person, browser) => {
                if let Some(count) = state.browsers.remove(&browser) {
                    state.take_back(person, count.failed);
                }
            }
            Guesser::Address(address) => {
                if let Some(count) = state.addresses.remove(&network(address)) {
                    state.altogether.failed = state.altogether.failed.saturating_sub(count.failed);
                }
            }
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

    fn ip(text: &str) -> Guesser {
        Guesser::Address(text.parse().unwrap())
    }

    fn v6(address: Ipv6Addr) -> Guesser {
        Guesser::Address(address.into())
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
                .begin(v6(Ipv6Addr::new(1, 2, 3, n as u16, 0, 0, 0, 1)), 0)
                .unwrap();
        }
        assert!(attempts.begin(ip("10.0.0.1"), 0).is_err());
        let attempts = Attempts::default();
        for n in 0..PER_ADDRESS {
            attempts
                .begin(v6(Ipv6Addr::new(1, 2, 3, 4, 0, 0, 0, n as u16)), 0)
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

    /// Behind Docker Desktop every client has one address: whoever guesses there blocks it, and
    /// everywhere too, but not a browser somebody signed in with before.
    #[test]
    fn a_known_browser_counts_on_its_own() {
        let attempts = Attempts::default();
        let (shared, admin, other) = (
            ip("172.17.0.1"),
            Guesser::Browser(Person::Admin, [1; 16]),
            Guesser::Browser(Person::Admin, [2; 16]),
        );
        for _ in 0..PER_ADDRESS {
            attempts.begin(shared, 0).unwrap();
        }
        for n in PER_ADDRESS..ALTOGETHER {
            attempts
                .begin(v6(Ipv6Addr::new(9, 9, 9, n as u16, 0, 0, 0, 1)), 0)
                .unwrap();
        }
        assert!(attempts.begin(shared, 0).is_err());
        assert!(
            attempts.begin(ip("10.0.0.9"), 0).is_err(),
            "everywhere is full"
        );
        for _ in 0..PER_BROWSER {
            attempts.begin(admin, 0).unwrap();
        }
        assert_eq!(attempts.begin(admin, 0), Err(601));
        attempts.begin(other, 0).unwrap();
        attempts.succeeded(other);
        assert!(
            attempts.begin(shared, 0).is_err(),
            "a browser clears no address"
        );
        attempts.begin(admin, WINDOW_MS).unwrap();
        attempts.undo(admin);
        attempts.succeeded(admin);
    }

    /// Neither everywhere nor the other people notice the browsers of one, however many there are.
    #[test]
    fn the_browsers_of_a_person_share_a_limit_of_their_own() {
        let attempts = Attempts::default();
        let anna = |n: u32| Guesser::Browser(Person::Member(1), [n as u8; 16]);
        let browsers = ALTOGETHER / PER_BROWSER;
        for n in 0..browsers {
            for _ in 0..PER_BROWSER {
                attempts.begin(anna(n), 0).unwrap();
            }
        }
        assert_eq!(attempts.begin(anna(200), 0), Err(601), "one more browser");
        for other in [Person::Admin, Person::Member(2)] {
            let other = Guesser::Browser(other, [250; 16]);
            attempts.begin(other, 0).unwrap();
            attempts.succeeded(other);
        }
        for n in 0..ALTOGETHER {
            attempts
                .begin(v6(Ipv6Addr::new(1, 2, 3, n as u16, 0, 0, 0, 1)), 0)
                .unwrap();
        }
        // A right password takes back the failures of its browser and no others.
        attempts.succeeded(anna(0));
        for _ in 0..PER_BROWSER {
            attempts.begin(anna(200), 0).unwrap();
        }
        assert!(attempts.begin(anna(201), 0).is_err());
        attempts.undo(anna(200));
        attempts.begin(anna(201), 0).unwrap();
        attempts.begin(anna(202), WINDOW_MS).unwrap();
    }
}
