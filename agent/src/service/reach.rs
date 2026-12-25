//! Whether the server answers, for the icon (ADR 0006). The agent calls it lost after
//! [`crate::timing::UNREACHABLE_AFTER`] of failed polls, counted only while the computer is awake
//! and only in the network where the server last answered: a notebook somewhere else cannot reach a
//! server at home, and nobody has to be told.

use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::access::write_private;
use crate::log::Trouble;
use crate::status::Link;
use crate::streak::Streak;

const FILE_NAME: &str = "route.json";
/// The longest time between two failed polls of an agent that is awake: a try and the longest wait
/// after it stay well below.
const MAX_GAP: Duration = Duration::from_secs(5 * 60);
/// How long the name of the server may take to be resolved.
const RESOLVE_WITHIN: Duration = Duration::from_secs(5);

/// The way to the server when it last answered. Kept, because after a restart the server may be
/// gone and the computer still at home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Route {
    /// [`crate::Access::origin`].
    origin: String,
    server: IpAddr,
    /// The address of this computer towards it.
    local: IpAddr,
}

pub(super) struct Reach {
    path: PathBuf,
    origin: String,
    address: String,
    after: Duration,
    streak: Streak,
    route: Option<Route>,
    link: Link,
    trouble: Trouble,
}

impl Reach {
    pub fn load(dir: &Path, origin: &str, address: &str, after: Duration) -> Self {
        let path = dir.join(FILE_NAME);
        let route = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice::<Route>(&text).ok())
            .filter(|route| route.origin == origin);
        Self {
            path,
            origin: origin.to_owned(),
            address: address.to_owned(),
            after,
            streak: Streak::default(),
            route,
            link: Link::Unknown,
            trouble: Trouble::new("the way to the server cannot be noted"),
        }
    }

    /// The server has answered.
    pub async fn answered(&mut self) -> Link {
        self.streak.end();
        self.link = Link::Answers;
        let known = self.route.as_ref();
        if known.is_none_or(|route| local_towards(route.server) != Some(route.local)) {
            if let Some((server, local)) = way_to(&self.address).await {
                let route = Route {
                    origin: self.origin.clone(),
                    server,
                    local,
                };
                let saved = save(&self.path, &route);
                self.trouble.note(saved);
                self.route = Some(route);
            }
        }
        self.link
    }

    /// A poll at `now` got no answer it could use.
    pub fn failed(&mut self, now: SystemTime) -> Link {
        let away = self.route.as_ref().is_some_and(|route| {
            local_towards(route.server).is_none_or(|local| !same_network(local, route.local))
        });
        self.note_failure(now, away)
    }

    fn note_failure(&mut self, now: SystemTime, away: bool) -> Link {
        if away {
            self.streak.end();
            self.link = Link::Unknown;
            return self.link;
        }
        let lasted = self.streak.note(now, MAX_GAP);
        if lasted >= self.after {
            self.link = Link::Lost;
        } else if lasted.is_zero() && self.link == Link::Lost {
            // Just woken: it has to show anew.
            self.link = Link::Unknown;
        }
        self.link
    }
}

fn save(path: &Path, route: &Route) -> io::Result<()> {
    let temporary = path.with_added_extension("tmp");
    let _ = fs::remove_file(&temporary);
    write_private(&temporary, &serde_json::to_vec(route)?)?;
    fs::rename(&temporary, path)
}

/// The server's address and the own one towards it.
async fn way_to(address: &str) -> Option<(IpAddr, IpAddr)> {
    let uri: hyper::Uri = address.parse().ok()?;
    let host = uri.host()?.trim_matches(['[', ']']);
    let port = uri.port_u16().unwrap_or(443);
    let resolved = tokio::time::timeout(RESOLVE_WITHIN, tokio::net::lookup_host((host, port)));
    let mut found = resolved.await.ok()?.ok()?;
    found.find_map(|server| Some((server.ip(), local_towards(server.ip())?)))
}

/// Which address of this computer a packet to `server` would come from; `None` without a way
/// there. Sends nothing.
fn local_towards(server: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = match server {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0)).ok()?;
    socket.connect(SocketAddr::new(server, 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// The first 24 bits of an IPv4 address and the first 64 of an IPv6 one, as home networks have
/// them. In a wider network another such part counts as elsewhere, which only means silence.
fn same_network(one: IpAddr, other: IpAddr) -> bool {
    match (one, other) {
        (IpAddr::V4(one), IpAddr::V4(other)) => one.octets()[..3] == other.octets()[..3],
        (IpAddr::V6(one), IpAddr::V6(other)) => one.octets()[..8] == other.octets()[..8],
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    const HOUR: Duration = Duration::from_secs(60 * 60);

    /// One failed poll a minute, from `from` for `minutes`; the state after the last one.
    fn fail(reach: &mut Reach, from: SystemTime, minutes: u32, away: bool) -> Link {
        let mut link = reach.link;
        for minute in 0..=minutes {
            link = reach.note_failure(from + Duration::from_secs(60) * minute, away);
        }
        link
    }

    #[test]
    fn lost_after_hours_awake_in_the_network_of_the_server() {
        let dir = TempDir::new("reach");
        let mut reach = Reach::load(dir.path(), "here", "http://127.0.0.1:1", 4 * HOUR);
        let start = SystemTime::UNIX_EPOCH;
        assert_eq!(fail(&mut reach, start, 239, false), Link::Unknown);
        let next = start + 4 * HOUR;
        assert_eq!(reach.note_failure(next, false), Link::Lost);
        // A night asleep: it shows anew.
        let woken = next + 10 * HOUR;
        assert_eq!(reach.note_failure(woken, false), Link::Unknown);
        assert_eq!(fail(&mut reach, woken, 200, false), Link::Unknown);
        // Somewhere else nothing counts, however long.
        assert_eq!(fail(&mut reach, woken + 4 * HOUR, 600, true), Link::Unknown);
        assert_eq!(
            reach.note_failure(woken + 15 * HOUR, false),
            Link::Unknown,
            "and starts anew at home"
        );
    }

    #[tokio::test]
    async fn the_way_to_the_server_is_kept_and_tells_where_home_is() {
        let dir = TempDir::new("reach-route");
        let mut reach = Reach::load(dir.path(), "here", "http://127.0.0.1:8480", HOUR);
        assert_eq!(reach.answered().await, Link::Answers);
        let loopback: IpAddr = Ipv4Addr::LOCALHOST.into();
        let again = Reach::load(dir.path(), "here", "http://127.0.0.1:8480", HOUR);
        assert_eq!(again.route.map(|route| route.local), Some(loopback));
        let other = Reach::load(dir.path(), "there", "http://127.0.0.1:8480", HOUR);
        assert_eq!(other.route, None, "of another access");
        // A way that now starts in another network: nothing is counted.
        let route = reach.route.as_mut().unwrap();
        route.local = Ipv4Addr::new(192, 0, 2, 9).into();
        let start = SystemTime::UNIX_EPOCH;
        for minute in 0..200 {
            let link = reach.failed(start + Duration::from_secs(60) * minute);
            assert_eq!(link, Link::Unknown);
        }
    }

    #[test]
    fn a_network_is_known_by_its_first_part() {
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        assert!(same_network(ip("192.168.178.4"), ip("192.168.178.200")));
        assert!(!same_network(ip("192.168.178.4"), ip("10.0.0.4")));
        assert!(same_network(ip("fd00:1:2:3::4"), ip("fd00:1:2:3:aaaa::1")));
        assert!(!same_network(ip("fd00:1:2:3::4"), ip("fd00:1:2:4::4")));
        assert!(!same_network(ip("::1"), ip("127.0.0.1")));
    }
}
