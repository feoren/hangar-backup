//! The invite: one line of text the admin hands to the agent. It looks like
//! `https://nas.local:8480/invite#<code>.<fingerprint>`; the part behind `#` stays in the browser
//! should somebody open it there.

use std::fmt;
use std::str::FromStr;

use crate::hex;

/// SHA-256 of the server's certificate in DER form.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint(pub [u8; 32]);

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        hex::write(f, &self.0)
    }
}

impl FromStr for Fingerprint {
    type Err = InviteError;

    fn from_str(text: &str) -> Result<Self, InviteError> {
        hex::parse(text).map(Self).ok_or(InviteError::Form)
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Invite {
    /// See [`validate_address`].
    pub address: String,
    /// Works once. Letters and digits.
    pub code: String,
    /// The only certificate the agent accepts. Without one the certificate must be valid for the
    /// address, as in a browser: the server is behind a reverse proxy.
    pub fingerprint: Option<Fingerprint>,
}

/// Hides the code.
impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invite({})", self.address)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InviteError {
    #[error("this is not an invite of Hangar Backup")]
    Form,
    #[error("the address must look like https://name:port")]
    Address,
    #[error("http:// would send the backups readable for everyone on the way; use https://")]
    Unencrypted,
}

const PATH: &str = "/invite#";

/// Checks a server address: scheme, host and perhaps a port, nothing behind. Plain HTTP passes
/// only to this very computer.
pub fn validate_address(address: &str) -> Result<(), InviteError> {
    let (encrypted, authority) = if let Some(rest) = address.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = address.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(InviteError::Address);
    };
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let (host, port) = rest.split_once(']').ok_or(InviteError::Address)?;
            host.parse::<std::net::Ipv6Addr>()
                .map_err(|_| InviteError::Address)?;
            (
                host,
                port.strip_prefix(':').or(port.is_empty().then_some("443")),
            )
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, Some("443")),
        },
    };
    let name = |c: u8| c.is_ascii_alphanumeric() || b"-._".contains(&c);
    let host_ok = authority.starts_with('[')
        || (!host.is_empty() && host.len() <= 253 && host.bytes().all(name));
    let port_ok = port.is_some_and(|port| {
        port.bytes().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
    });
    if !host_ok || !port_ok {
        return Err(InviteError::Address);
    }
    if !encrypted && !["localhost", "127.0.0.1", "::1"].contains(&host) {
        return Err(InviteError::Unencrypted);
    }
    Ok(())
}

impl fmt::Display for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{PATH}{}", self.address, self.code)?;
        match &self.fingerprint {
            Some(fingerprint) => write!(f, ".{fingerprint}"),
            None => Ok(()),
        }
    }
}

impl FromStr for Invite {
    type Err = InviteError;

    fn from_str(text: &str) -> Result<Self, InviteError> {
        let (address, secret) = text.trim().split_once(PATH).ok_or(InviteError::Form)?;
        validate_address(address)?;
        let (code, fingerprint) = match secret.split_once('.') {
            Some((code, text)) => (code, Some(text.parse()?)),
            None => (secret, None),
        };
        if code.is_empty() || code.len() > 100 || !code.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err(InviteError::Form);
        }
        Ok(Self {
            address: address.into(),
            code: code.into(),
            fingerprint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invite_comes_back_from_its_text() {
        for fingerprint in [None, Some(Fingerprint([0xab; 32]))] {
            let invite = Invite {
                address: "https://nas.local:8480".into(),
                code: "c0de".into(),
                fingerprint,
            };
            assert_eq!(format!(" {invite}\n").parse(), Ok(invite.clone()));
            assert!(!format!("{invite:?}").contains("c0de"));
        }
    }

    #[test]
    fn cut_or_foreign_texts_are_refused() {
        let good = format!("https://a/invite#c0de.{}", "ab".repeat(32));
        assert!(good.parse::<Invite>().is_ok());
        for text in [
            "",
            "https://a",
            "https://a/invite#",
            "https://a/other#c0de",
            "https://a/invite#c0de.",
            "https://a/invite#c0 de",
            &good[..good.len() - 1],
        ] {
            assert_eq!(text.parse::<Invite>(), Err(InviteError::Form), "{text}");
        }
    }

    #[test]
    fn addresses_are_a_scheme_a_host_and_a_port() {
        for address in [
            "https://nas",
            "https://nas.local:8480",
            "https://192.168.1.2:443",
            "https://[fe80::1]:8480",
            "https://[::1]",
            "http://localhost:8080",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
        ] {
            assert_eq!(validate_address(address), Ok(()), "{address}");
        }
        for address in [
            "",
            "nas",
            "ftp://nas",
            "https://",
            "https://nas/",
            "https://nas/path",
            "https://me@nas",
            "https://nas:",
            "https://nas:0",
            "https://nas:+1",
            "https://nas:65536",
            "https://nas:1:2",
            "https://[::1",
            "https://[nas]",
            "https://[::1]x",
            "https://na s",
            "https://nas#x",
        ] {
            assert_eq!(
                validate_address(address),
                Err(InviteError::Address),
                "{address}"
            );
        }
        for address in [
            "http://nas:8480",
            "http://localhost.evil.org",
            "http://127.0.0.1.org",
        ] {
            assert_eq!(
                validate_address(address),
                Err(InviteError::Unencrypted),
                "{address}"
            );
        }
    }
}
