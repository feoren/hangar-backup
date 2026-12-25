//! What the browser loads by itself: a download, a picture, a PDF. It sends the session's cookie
//! along but not the secret of the page, and the cookie alone opens nothing. The page therefore asks
//! for a ticket right before, which goes into the address: for this session, this one address, one
//! GET and a minute. The cookie is still asked for, so the address alone opens nothing either, and
//! one that a proxy wrote into its log was used up before.
//!
//! Tickets are kept in memory only: after a restart the page asks for another one.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use zeroize::Zeroizing;

use crate::admin::Session;
use crate::secret::{self, NoRandomness};

/// From asking for one until the browser has begun to load. A download goes on after that.
pub const LIFE_MS: i64 = 60 * 1000;
/// Of one session that were not used yet; the oldest gives way.
pub const PER_SESSION: usize = 32;
/// What the browser loads by itself, below `/snapshots/{id}/`. All of it only reads.
const LOADED: [&str; 5] = ["file", "preview", "zip", "image/file", "image/zip"];

#[derive(Debug, thiserror::Error)]
pub enum TicketError {
    #[error("there are no tickets for this address")]
    Address,
    #[error(transparent)]
    Random(#[from] NoRandomness),
}

struct Ticket {
    session: Session,
    /// The hash of path and query below `/api/v1`, exactly as they are asked for.
    address: [u8; 32],
    made_ms: i64,
}

impl Ticket {
    /// Also over after the clock was set back.
    fn is_open(&self, now_ms: i64) -> bool {
        (self.made_ms..self.made_ms + LIFE_MS).contains(&now_ms)
    }
}

/// By the hash of the ticket, so how long looking takes tells nothing about one.
#[derive(Default)]
pub struct Tickets(Mutex<HashMap<[u8; 32], Ticket>>);

impl Tickets {
    fn all(&self) -> MutexGuard<'_, HashMap<[u8; 32], Ticket>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the session may see what is at the address is asked when it is loaded.
    pub fn issue(
        &self,
        session: Session,
        address: &str,
        now_ms: i64,
    ) -> Result<Zeroizing<String>, TicketError> {
        if !is_loaded(address) {
            return Err(TicketError::Address);
        }
        let ticket = secret::token()?;
        let mut all = self.all();
        all.retain(|_, one| one.is_open(now_ms));
        let own = all
            .iter()
            .filter(|(_, one)| one.session.is_same(session))
            .map(|(hash, one)| (one.made_ms, *hash));
        if own.clone().count() >= PER_SESSION {
            if let Some((_, oldest)) = own.min() {
                all.remove(&oldest);
            }
        }
        let made = Ticket {
            session,
            address: secret::hash(address),
            made_ms: now_ms,
        };
        all.insert(secret::hash(&ticket), made);
        Ok(ticket)
    }

    /// Whose ticket it is, once: it is used up even if it was for another address. The caller asks
    /// whether the session is still good and the browser has its cookie.
    pub fn redeem(&self, ticket: &str, address: &str, now_ms: i64) -> Option<Session> {
        let ticket = self.all().remove(&secret::hash(ticket))?;
        (ticket.is_open(now_ms) && ticket.address == secret::hash(address))
            .then_some(ticket.session)
    }
}

fn is_loaded(address: &str) -> bool {
    let path = address.split_once('?').map_or(address, |(path, _)| path);
    let rest = path.strip_prefix("/snapshots/");
    rest.and_then(|rest| rest.split_once('/'))
        .is_some_and(|(id, what)| {
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && LOADED.contains(&what)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_browser_loads_has_tickets() {
        for good in [
            "/snapshots/7/file?path=/a",
            "/snapshots/7/preview?path=/a%3Fb",
            "/snapshots/7/zip",
            "/snapshots/7/image/file?partition=1&path=/a",
            "/snapshots/7/image/zip?partition=1",
        ] {
            assert!(is_loaded(good), "{good}");
        }
        for bad in [
            "",
            "/",
            "/devices",
            "/snapshots/7",
            "/snapshots/7/entries",
            "/snapshots//file",
            "/snapshots/x/file",
            "/snapshots/7/../8/file",
            "/snapshots/7/image/entries",
            "/devices?path=/snapshots/7/file",
            "https://example.org/snapshots/7/file",
        ] {
            assert!(!is_loaded(bad), "{bad}");
        }
    }

    #[test]
    fn a_ticket_is_for_one_address_once_and_for_a_minute() {
        let tickets = Tickets::default();
        let session = Session::invented(1);
        let address = "/snapshots/7/file?path=/a";
        let issue = |now| {
            let made = tickets.issue(session, address, now);
            made.unwrap()
        };
        let good = issue(0);
        assert!(tickets.redeem(&good, address, LIFE_MS - 1).is_some());
        assert!(tickets.redeem(&good, address, LIFE_MS - 1).is_none());
        let late = issue(0);
        assert!(tickets.redeem(&late, address, LIFE_MS).is_none());
        let early = issue(10);
        assert!(tickets.redeem(&early, address, 9).is_none());
        let elsewhere = issue(0);
        let other = "/snapshots/8/file?path=/a";
        assert!(tickets.redeem(&elsewhere, other, 1).is_none());
        assert!(tickets.redeem(&elsewhere, address, 1).is_none());
    }

    #[test]
    fn a_session_pushes_out_only_its_own_tickets() {
        let tickets = Tickets::default();
        let address = "/snapshots/7/zip";
        let issue = |session, now| {
            let made = tickets.issue(session, address, now);
            made.unwrap()
        };
        let other = issue(Session::invented(2), 0);
        let own: Vec<_> = (0..=PER_SESSION as i64)
            .map(|now| issue(Session::invented(1), now))
            .collect();
        assert_eq!(tickets.all().len(), PER_SESSION + 1);
        assert!(tickets.redeem(&own[0], address, 40).is_none());
        assert!(tickets.redeem(&own[1], address, 40).is_some());
        assert!(tickets.redeem(&other, address, 40).is_some());
        issue(Session::invented(1), LIFE_MS * 2);
        assert_eq!(tickets.all().len(), 1, "those that are over are forgotten");
    }
}
