//! A sign of life for a monitoring service of the admin, such as Healthchecks or Uptime Kuma. A
//! server that is down can tell nobody; the service tells when the signs stop coming. So one goes
//! out only when the store could take a backup ([`Store::prove_working`]).
//!
//! Only the environment names the address: no session makes the server talk to one of its choice.
//! The address is a secret, for whoever knows it can pretend that all is well. It appears in no log,
//! no error and no answer, and a request says nothing about this server.

use std::fmt;
use std::pin::pin;
use std::time::Duration;

use hyper::body::Bytes;
use hyper::Request;
use tokio::time::{sleep_until, timeout, Instant};

use crate::app::App;
use crate::outgoing::{Address, Outgoing, OutgoingError};
use crate::store::{Store, StoreError};

const DEFAULT_SECONDS: u64 = 5 * 60;
/// Healthchecks and Uptime Kuma think in minutes; more often only wears the disk.
const MIN_SECONDS: u64 = 60;
const MAX_SECONDS: u64 = 24 * 60 * 60;
/// Before the first one, so a server that ends again and again right after its start stays silent.
/// Also before the next try after a failed one, so a short trouble costs no whole interval.
const REST: Duration = Duration::from_secs(60);
/// For a busy disk: a write to the database alone may wait 10 seconds for another one.
const STORE_LIMIT: Duration = Duration::from_secs(60);
const SERVICE_LIMIT: Duration = Duration::from_secs(30);
const MAX_ANSWER_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum HeartbeatError {
    #[error("HANGAR_BACKUP_HEARTBEAT_URL must be a complete http:// or https:// address, without a user name, spaces or #")]
    Url,
    #[error("HANGAR_BACKUP_HEARTBEAT_SECONDS must be a whole number from 60 to 86400")]
    Seconds,
}

#[derive(Clone)]
pub struct Heartbeat {
    address: Address,
    pub every: Duration,
    /// Before the first one and after a failed one.
    pub rest: Duration,
    pub store_limit: Duration,
    pub service_limit: Duration,
}

/// Without the address.
impl fmt::Debug for Heartbeat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Heartbeat")
            .field("every", &self.every)
            .finish_non_exhaustive()
    }
}

/// Why no heartbeat went out, or none arrived. No text holds the address.
#[derive(Debug, thiserror::Error)]
enum Trouble {
    #[error("no heartbeat goes out, because the store does not work: {0}")]
    Store(StoreError),
    #[error("no heartbeat goes out, because the store takes too long to answer")]
    Slow,
    #[error("the monitoring service did not take a heartbeat: {}", for_log(.0))]
    Service(OutgoingError),
}

/// The libraries for TLS and HTTP may name the host in their errors.
fn for_log(error: &OutgoingError) -> String {
    match error {
        OutgoingError::Tls(_) => {
            "no encrypted connection; is its certificate valid and publicly trusted?".to_owned()
        }
        OutgoingError::Http(_) => "the connection broke, or the answer is no HTTP".to_owned(),
        error => error.to_string(),
    }
}

/// The kind of trouble the log named last. The same one again is not worth another line.
#[derive(Default)]
struct Told(Option<std::mem::Discriminant<Trouble>>);

impl Told {
    fn trouble(&mut self, trouble: &Trouble) {
        let kind = Some(std::mem::discriminant(trouble));
        if self.0 != kind {
            eprintln!("error: {trouble}");
            self.0 = kind;
        }
    }

    fn fine(&mut self) {
        if self.0.take().is_some() {
            println!("the monitoring service gets heartbeats again");
        }
    }
}

impl Heartbeat {
    /// `None` without an address. The interval must be valid also then.
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, HeartbeatError> {
        let seconds = match get("HANGAR_BACKUP_HEARTBEAT_SECONDS") {
            Some(text) => text.parse().map_err(|_| HeartbeatError::Seconds)?,
            None => DEFAULT_SECONDS,
        };
        if !(MIN_SECONDS..=MAX_SECONDS).contains(&seconds) {
            return Err(HeartbeatError::Seconds);
        }
        let Some(url) = get("HANGAR_BACKUP_HEARTBEAT_URL") else {
            return Ok(None);
        };
        Ok(Some(Self {
            address: Address::parse(&url).ok_or(HeartbeatError::Url)?,
            every: Duration::from_secs(seconds),
            rest: REST,
            store_limit: STORE_LIMIT,
            service_limit: SERVICE_LIMIT,
        }))
    }

    async fn run(&self, store: &Store, out: &Outgoing) {
        let mut told = Told::default();
        let mut next = Instant::now() + self.rest;
        loop {
            sleep_until(next).await;
            let begun = Instant::now();
            next = match self.beat(store, out, &mut told).await {
                Ok(()) => {
                    told.fine();
                    begun + self.every
                }
                Err(trouble) => {
                    told.trouble(&trouble);
                    Instant::now() + self.rest.min(self.every)
                }
            };
        }
    }

    async fn beat(&self, store: &Store, out: &Outgoing, told: &mut Told) -> Result<(), Trouble> {
        let mut proof = pin!(store.prove_working());
        match timeout(self.store_limit, &mut proof).await {
            Ok(proven) => proven.map_err(Trouble::Store)?,
            Err(_) => {
                told.trouble(&Trouble::Slow);
                // A disk that hangs holds a thread. Waiting for it keeps that at one.
                proof.await.map_err(Trouble::Store)?;
                return Err(Trouble::Slow);
            }
        }
        self.send(out).await.map_err(Trouble::Service)
    }

    /// `GET`, because Uptime Kuma's older versions take nothing else.
    async fn send(&self, out: &Outgoing) -> Result<(), OutgoingError> {
        let request = Request::get(&self.address.path)
            .header("user-agent", "hangar-backup-server")
            .body(Bytes::new())
            .map_err(|_| OutgoingError::Forbidden)?;
        // A connection of its own each time: no service holds one open for minutes.
        let mut site = out.site(self.address.clone());
        let answer = site.send(request, MAX_ANSWER_BYTES, self.service_limit);
        answer.await?.accepted().map(drop)
    }
}

impl App {
    /// Sends heartbeats until the server stops, beside everything else. One that is on its way then
    /// is dropped.
    pub async fn send_heartbeats(&self) {
        let Some(heartbeat) = &self.heartbeat else {
            return;
        };
        let mut stopping = self.stopping.subscribe();
        tokio::select! {
            () = heartbeat.run(&self.store, &self.outgoing) => {}
            _ = stopping.wait_for(|stop| *stop) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(url: &str, seconds: &str) -> Result<Option<Heartbeat>, HeartbeatError> {
        Heartbeat::read(|name| {
            let value = match name {
                "HANGAR_BACKUP_HEARTBEAT_URL" => url,
                "HANGAR_BACKUP_HEARTBEAT_SECONDS" => seconds,
                _ => "",
            };
            Some(value.to_owned()).filter(|value| !value.is_empty())
        })
    }

    const URL: &str = "https://ping.example/secret-id";

    #[test]
    fn without_an_address_there_are_none() {
        assert!(read("", "").unwrap().is_none());
        assert!(read("", "600").unwrap().is_none());
        assert_eq!(read("", "x").unwrap_err(), HeartbeatError::Seconds);
    }

    #[test]
    fn the_interval_has_a_default_and_limits() {
        let every = |seconds| read(URL, seconds).map(|it| it.unwrap().every.as_secs());
        assert_eq!(every(""), Ok(300));
        assert_eq!(every("60"), Ok(60));
        assert_eq!(every("86400"), Ok(86400));
        for wrong in [
            "0",
            "59",
            "86401",
            "-60",
            "5m",
            "60.5",
            "99999999999999999999",
        ] {
            assert_eq!(every(wrong), Err(HeartbeatError::Seconds), "{wrong}");
        }
    }

    #[test]
    fn a_wrong_address_is_refused_and_not_repeated() {
        for wrong in [
            "ping.example/secret-id",
            "ftp://ping.example/secret-id",
            "https://user:secret-id@ping.example/",
            "https://ping.example/secret-id ",
            "https://ping.example/#secret-id",
        ] {
            let error = read(wrong, "").unwrap_err();
            assert_eq!(error, HeartbeatError::Url, "{wrong}");
            assert!(!format!("{error} {error:?}").contains("secret"));
        }
    }

    #[test]
    fn what_can_be_printed_does_not_hold_the_address() {
        let heartbeat = format!("{:?}", read(URL, "").unwrap());
        assert!(!heartbeat.contains("secret") && !heartbeat.contains("example"));
        let named = std::io::Error::other("not valid for ping.example");
        let trouble = Trouble::Service(OutgoingError::Tls(named)).to_string();
        assert!(!trouble.contains("example"), "{trouble}");
    }
}
