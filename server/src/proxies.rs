//! The reverse proxies whose `X-Forwarded-For` counts. Everybody else could name any address there
//! and so get around the limits that the sign-in keeps per address.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Loopback and the private networks: Docker's own, a proxy on this machine or in the same network.
const DEFAULT: [(IpAddr, u8); 6] = [
    (IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)), 8),
    (IpAddr::V6(Ipv6Addr::LOCALHOST), 128),
    (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)), 8),
    (IpAddr::V4(Ipv4Addr::new(172, 16, 0, 0)), 12),
    (IpAddr::V4(Ipv4Addr::new(192, 168, 0, 0)), 16),
    (IpAddr::V6(Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0)), 7),
];

/// Far more than anybody lists; it keeps a mistake in the setting from slowing every request.
const MAX_NETWORKS: usize = 64;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProxiesError {
    #[error("HANGAR_BACKUP_TRUSTED_PROXIES must be `none` or addresses with an optional /prefix, separated by commas")]
    Invalid,
    /// Its prefix would count the 96 bits in front of the IPv4 address, so a `/8` would take in
    /// far more than meant.
    #[error("HANGAR_BACKUP_TRUSTED_PROXIES: write IPv4 addresses as such, for example 10.0.0.0/8 and not ::ffff:10.0.0.0/104")]
    Mapped,
}

/// One network: an address and how many of its leading bits count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Network {
    address: IpAddr,
    prefix: u8,
}

impl Network {
    fn parse(text: &str) -> Result<Self, ProxiesError> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().map_err(|_| ProxiesError::Invalid)?;
        if matches!(address, IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some()) {
            return Err(ProxiesError::Mapped);
        }
        let bits = bits(address);
        let prefix = match prefix {
            // Digits only: `u8::from_str` would also take a sign.
            Some(prefix) if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) => {
                prefix.parse::<u8>().map_err(|_| ProxiesError::Invalid)?
            }
            Some(_) => return Err(ProxiesError::Invalid),
            None => bits,
        };
        if prefix > bits {
            return Err(ProxiesError::Invalid);
        }
        Ok(Self { address, prefix })
    }

    fn contains(&self, address: IpAddr) -> bool {
        match (self.address, address) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(network) & mask == u32::from(address) & mask
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(network) & mask == u128::from(address) & mask
            }
            _ => false,
        }
    }
}

fn bits(address: IpAddr) -> u8 {
    match address {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

/// Whose `X-Forwarded-For` the server believes, from `HANGAR_BACKUP_TRUSTED_PROXIES`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedProxies(Vec<Network>);

impl Default for TrustedProxies {
    fn default() -> Self {
        Self(
            DEFAULT
                .iter()
                .map(|&(address, prefix)| Network { address, prefix })
                .collect(),
        )
    }
}

impl TrustedProxies {
    /// Nobody: every request counts from the address it came from.
    pub fn none() -> Self {
        Self(Vec::new())
    }

    /// `none`, or networks such as `10.0.0.0/8, 192.168.1.2, fd00::/8`.
    pub fn parse(text: &str) -> Result<Self, ProxiesError> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("none") {
            return Ok(Self::none());
        }
        let networks = text
            .split(',')
            .map(|one| Network::parse(one.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        if networks.is_empty() || networks.len() > MAX_NETWORKS {
            return Err(ProxiesError::Invalid);
        }
        Ok(Self(networks))
    }

    /// Also an IPv4 address that comes as an IPv6 one, as on a socket that takes both.
    pub fn contains(&self, address: IpAddr) -> bool {
        let address = address.to_canonical();
        self.0.iter().any(|network| network.contains(address))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn by_default_loopback_and_private_networks_count() {
        let trusted = TrustedProxies::default();
        for inside in [
            "127.0.0.1",
            "::1",
            "10.1.2.3",
            "172.17.0.1",
            "172.31.255.255",
            "192.168.65.1",
            "fd12::1",
            "::ffff:172.18.0.2",
        ] {
            assert!(trusted.contains(ip(inside)), "{inside}");
        }
        for outside in [
            "8.8.8.8",
            "172.32.0.1",
            "192.169.0.1",
            "2001:db8::1",
            "fe80::1",
        ] {
            assert!(!trusted.contains(ip(outside)), "{outside}");
        }
    }

    #[test]
    fn a_list_of_networks_and_single_addresses() {
        let trusted =
            TrustedProxies::parse(" 203.0.113.0/24, 198.51.100.7 ,2001:db8::/32").unwrap();
        assert!(trusted.contains(ip("203.0.113.200")));
        assert!(!trusted.contains(ip("203.0.114.1")));
        assert!(trusted.contains(ip("198.51.100.7")));
        assert!(!trusted.contains(ip("198.51.100.8")));
        assert!(trusted.contains(ip("2001:db8:ffff::1")));
        assert!(!trusted.contains(ip("127.0.0.1")), "only what is listed");
        let everyone = TrustedProxies::parse("0.0.0.0/0").unwrap();
        assert!(everyone.contains(ip("8.8.8.8")) && !everyone.contains(ip("::2")));
    }

    #[test]
    fn none_trusts_nobody() {
        let trusted = TrustedProxies::parse("none").unwrap();
        assert_eq!(trusted, TrustedProxies::none());
        assert!(!trusted.contains(ip("127.0.0.1")));
    }

    #[test]
    fn anything_else_is_refused() {
        for wrong in [
            "",
            ",",
            "10.0.0.0/33",
            "::/129",
            "10.0.0.0/",
            "10.0.0.0/+8",
            "10.0.0.0/-1",
            "10.0.0/8",
            "example.org",
            "10.0.0.0/8,",
            "10.0.0.0/8 192.168.0.0/16",
        ] {
            assert_eq!(
                TrustedProxies::parse(wrong),
                Err(ProxiesError::Invalid),
                "{wrong:?}"
            );
        }
        let many = vec!["10.0.0.1"; MAX_NETWORKS + 1].join(",");
        assert_eq!(TrustedProxies::parse(&many), Err(ProxiesError::Invalid));
        for mapped in [
            "::ffff:10.0.0.0/104",
            "::ffff:192.168.1.2",
            "10.0.0.1, ::ffff:a00:1",
        ] {
            assert_eq!(
                TrustedProxies::parse(mapped),
                Err(ProxiesError::Mapped),
                "{mapped:?}"
            );
        }
    }
}
