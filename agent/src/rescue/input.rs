//! What somebody types: the server's address and the code, forgiving what can be forgiven.

use hangar_backup_protocol::disk::{RescueKey, RESCUE_CODE_CHARS};
use hangar_backup_protocol::validate_address;

/// The server's own port as `docker-compose.yml` publishes it.
const OWN_PORT: u16 = 8480;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressProblem {
    /// `http://`: never used.
    Plain,
    Bad,
}

/// Host and port as typed, without `https://`, a path or an invite's end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    host: String,
    port: Option<u16>,
}

impl Address {
    pub fn read(typed: &str) -> Result<Self, AddressProblem> {
        let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
        let lower = typed.to_ascii_lowercase();
        if lower.starts_with("http:") {
            return Err(AddressProblem::Plain);
        }
        let rest = lower
            .strip_prefix("https:")
            .unwrap_or(&lower)
            .trim_start_matches('/');
        let rest = rest.split(['/', '#', '?']).next().unwrap_or_default();
        let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
            let (host, after) = inner.split_once(']').ok_or(AddressProblem::Bad)?;
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':').ok_or(AddressProblem::Bad)?),
            };
            (format!("[{host}]"), port)
        } else if rest.matches(':').count() > 1 {
            // A bare IPv6 address.
            (format!("[{rest}]"), None)
        } else {
            match rest.split_once(':') {
                Some((host, port)) => (host.to_owned(), Some(port)),
                None => (rest.to_owned(), None),
            }
        };
        let port = match port {
            None => None,
            Some(port) => Some(
                port.parse()
                    .ok()
                    .filter(|port| *port > 0)
                    .ok_or(AddressProblem::Bad)?,
            ),
        };
        let address = Self { host, port };
        validate_address(&address.with(port.unwrap_or(443))).map_err(|_| AddressProblem::Bad)?;
        Ok(address)
    }

    fn with(&self, port: u16) -> String {
        match port {
            443 => format!("https://{}", self.host),
            _ => format!("https://{}:{port}", self.host),
        }
    }

    /// Where the server may be. A code with a fingerprint means a server with its own
    /// certificate, on its own port first; one without, a server behind a proxy.
    pub fn candidates(&self, own_certificate: bool) -> Vec<String> {
        match (self.port, own_certificate) {
            (Some(port), _) => vec![self.with(port)],
            (None, true) => vec![self.with(OWN_PORT), self.with(443)],
            (None, false) => vec![self.with(443), self.with(OWN_PORT)],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeProblem {
    /// This group does not have 4 characters.
    Group(usize),
    /// This group holds what no code has.
    Character(usize),
    /// The number of characters typed, when no group can be named.
    Count(usize),
}

/// The characters of what was typed that count.
pub fn code_count(typed: &str) -> usize {
    typed
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .count()
}

fn forgiven(c: char) -> bool {
    let c = c.to_ascii_uppercase();
    c.is_ascii_alphanumeric() && c != 'U'
}

/// Reads a code, and says where it is wrong as far as that can be told.
pub fn read_code(typed: &str) -> Result<RescueKey, CodeProblem> {
    let groups: Vec<&str> = typed
        .split(|c: char| c == '-' || c.is_whitespace())
        .filter(|group| !group.is_empty())
        .collect();
    for (number, group) in groups.iter().enumerate() {
        // Whoever typed dashes told where the groups are.
        let place = |at: usize| {
            if groups.len() > 1 {
                number + 1
            } else {
                at / 4 + 1
            }
        };
        if let Some(at) = group.chars().position(|c| !forgiven(c)) {
            return Err(CodeProblem::Character(place(at)));
        }
    }
    let count = code_count(typed);
    if groups.len() == 8 {
        if let Some(number) = groups.iter().position(|group| group.chars().count() != 4) {
            return Err(CodeProblem::Group(number + 1));
        }
    }
    if count != RESCUE_CODE_CHARS {
        let short = groups.iter().position(|group| group.chars().count() != 4);
        return Err(match short {
            Some(number) if groups.len() > 1 => CodeProblem::Group(number + 1),
            _ => CodeProblem::Count(count),
        });
    }
    RescueKey::read(typed).map_err(|_| CodeProblem::Count(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_forgiven_but_never_unencrypted() {
        let list = |typed: &str, own| Address::read(typed).unwrap().candidates(own);
        assert_eq!(
            list(" Backup.Example.com ", true),
            [
                "https://backup.example.com:8480",
                "https://backup.example.com"
            ]
        );
        assert_eq!(
            list("192.168.1.10", false),
            ["https://192.168.1.10", "https://192.168.1.10:8480"]
        );
        assert_eq!(
            list("https://host:9000/invite#x", true),
            ["https://host:9000"]
        );
        assert_eq!(list("fd00::5", true)[0], "https://[fd00::5]:8480");
        assert_eq!(list("[fd00::5]:9", true), ["https://[fd00::5]:9"]);
        for typed in ["http://host", "HTTP://host:8480"] {
            assert_eq!(Address::read(typed), Err(AddressProblem::Plain), "{typed}");
        }
        for typed in ["", "host:0", "host:x", "a@b", "ho st!", "ftp://x"] {
            assert_eq!(Address::read(typed), Err(AddressProblem::Bad), "{typed}");
        }
    }

    #[test]
    fn a_code_is_forgiven_and_the_wrong_group_named() {
        let code = RescueKey::new([0, 1, 2, 3, 4, 5, 6, 7, 8, 9], None).code();
        let typed = code.replace('0', "o").replace('1', "l").to_lowercase();
        assert!(read_code(&typed).is_ok());
        assert!(read_code(&code.replace('-', "")).is_ok());
        let mut groups: Vec<String> = code.split('-').map(str::to_owned).collect();
        groups[2].pop();
        assert_eq!(read_code(&groups.join("-")), Err(CodeProblem::Group(3)));
        groups[2].push('U');
        assert_eq!(read_code(&groups.join("-")), Err(CodeProblem::Character(3)));
        assert_eq!(read_code(&groups.concat()), Err(CodeProblem::Character(3)));
        assert_eq!(read_code(&code[..20]), Err(CodeProblem::Count(16)));
        assert_eq!(
            read_code(&code.replace('-', "")[1..]),
            Err(CodeProblem::Count(31))
        );
    }
}
