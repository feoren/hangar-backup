//! Settings from the environment.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use hangar_backup_protocol::{validate_address, InviteError};

use crate::heartbeat::{Heartbeat, HeartbeatError};
use crate::proxies::{ProxiesError, TrustedProxies};
use crate::store::copying::{CopyFolder, Inside};

const DEFAULT_PORT: u16 = 8080;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("HANGAR_BACKUP_PORT is not a port")]
    Port,
    #[error("HANGAR_BACKUP_BIND is not an IP address")]
    Bind,
    #[error("HANGAR_BACKUP_TLS must be `on` or `off`")]
    Tls,
    #[error("with HANGAR_BACKUP_TLS=off, set HANGAR_BACKUP_PUBLIC_URL to the https:// address of the reverse proxy; without one, passwords and backups would be readable for everyone in the network")]
    NoProxy,
    #[error("HANGAR_BACKUP_COPY must be another folder than the data and the configuration, best on another disk")]
    Copy,
    #[error("HANGAR_BACKUP_PUBLIC_URL: {0}")]
    PublicUrl(#[from] InviteError),
    #[error(transparent)]
    TrustedProxies(#[from] ProxiesError),
    #[error(transparent)]
    Heartbeat(#[from] HeartbeatError),
}

#[derive(Debug, Clone)]
pub struct Config {
    pub address: SocketAddr,
    pub data: PathBuf,
    pub config: PathBuf,
    /// The server's own certificate. Off only behind a reverse proxy that brings its own.
    pub tls: bool,
    /// The address devices and browsers reach the server under. Without it an invite names the
    /// address the admin's browser used.
    pub public_url: Option<String>,
    /// The folder with the agent programs the server hands out (ADR 0004). Without it there are none.
    pub agents: Option<PathBuf>,
    /// Whose `X-Forwarded-For` counts without TLS of the server's own. By default loopback and the
    /// private networks.
    pub trusted_proxies: TrustedProxies,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::read(from_env)
    }

    /// The sign of life for a monitoring service. Only the environment names its address: from the
    /// web interface nobody makes the server talk to one, or silences it.
    pub fn heartbeat() -> Result<Option<Heartbeat>, ConfigError> {
        Ok(Heartbeat::read(from_env)?)
    }

    /// The folder for the second copy, such as a USB disk or a NAS. Only the environment names it:
    /// from the web interface nobody makes the server write anywhere.
    /// One inside the store itself would be lost with it.
    pub fn copy_folder(&self) -> Result<Option<CopyFolder>, ConfigError> {
        let Some(folder) = from_env("HANGAR_BACKUP_COPY") else {
            return Ok(None);
        };
        let folder = self.copy_at(folder.into());
        // Another trouble may be over later, such as a disk that is not plugged in. Every use of
        // the folder looks again.
        match folder.open() {
            Err(error) if Inside::is(&error) => Err(ConfigError::Copy),
            _ => Ok(Some(folder)),
        }
    }

    pub fn copy_at(&self, folder: PathBuf) -> CopyFolder {
        CopyFolder::new(folder, vec![self.data.clone(), self.config.clone()])
    }

    fn read(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let port = match get("HANGAR_BACKUP_PORT") {
            Some(text) => text.parse().map_err(|_| ConfigError::Port)?,
            None => DEFAULT_PORT,
        };
        // Loopback unless told otherwise; the image sets 0.0.0.0 and the port mapping decides.
        let bind = match get("HANGAR_BACKUP_BIND") {
            Some(text) => text.parse().map_err(|_| ConfigError::Bind)?,
            None => IpAddr::from(Ipv4Addr::LOCALHOST),
        };
        let tls = match get("HANGAR_BACKUP_TLS").as_deref() {
            None | Some("on") => true,
            Some("off") => false,
            Some(_) => return Err(ConfigError::Tls),
        };
        let public_url = match get("HANGAR_BACKUP_PUBLIC_URL") {
            Some(url) => {
                let url = url.trim_end_matches('/').to_owned();
                validate_address(&url)?;
                Some(url)
            }
            None => None,
        };
        let trusted_proxies = match get("HANGAR_BACKUP_TRUSTED_PROXIES") {
            Some(text) => TrustedProxies::parse(&text)?,
            None => TrustedProxies::default(),
        };
        if !tls && public_url.is_none() && !bind.is_loopback() {
            return Err(ConfigError::NoProxy);
        }
        // The image sets both folders; without it they lie in the working folder.
        let folder = |name, default: &str| get(name).map_or_else(|| default.into(), PathBuf::from);
        Ok(Self {
            address: SocketAddr::new(bind, port),
            data: folder("HANGAR_BACKUP_DATA", "data"),
            config: folder("HANGAR_BACKUP_CONFIG", "config"),
            tls,
            public_url,
            agents: get("HANGAR_BACKUP_AGENTS").map(PathBuf::from),
            trusted_proxies,
        })
    }

    /// Without TLS of its own and open to the network, while every private network counts as a
    /// proxy: then anyone in the LAN can name any address in `X-Forwarded-For` and so get around
    /// the limits that the sign-in keeps per address. Worth a warning at the start.
    pub fn trusts_the_whole_network(&self) -> bool {
        !self.tls
            && !self.address.ip().is_loopback()
            && self.trusted_proxies == TrustedProxies::default()
    }
}

fn from_env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(settings: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::read(|name| {
            let found = settings.iter().find(|(key, _)| *key == name)?;
            Some(found.1.to_owned())
        })
    }

    #[test]
    fn without_settings_the_server_is_encrypted_and_local() {
        let config = read(&[]).unwrap();
        assert!(config.tls && config.address.ip().is_loopback());
        assert_eq!(config.public_url, None);
        assert_eq!(config.agents, None);
        let config = read(&[("HANGAR_BACKUP_AGENTS", "/agents")]).unwrap();
        assert_eq!(config.agents, Some(PathBuf::from("/agents")));
    }

    #[test]
    fn unencrypted_only_behind_a_proxy_or_on_this_machine() {
        let off = ("HANGAR_BACKUP_TLS", "off");
        let open = ("HANGAR_BACKUP_BIND", "0.0.0.0");
        let url = ("HANGAR_BACKUP_PUBLIC_URL", "https://nas");
        assert!(read(&[off]).is_ok());
        assert!(matches!(read(&[off, open]), Err(ConfigError::NoProxy)));
        assert!(read(&[off, open, url]).is_ok());
        assert!(read(&[open]).is_ok());
    }

    #[test]
    fn wrong_settings_stop_the_start() {
        assert!(matches!(
            read(&[("HANGAR_BACKUP_TLS", "no")]),
            Err(ConfigError::Tls)
        ));
        assert!(matches!(
            read(&[("HANGAR_BACKUP_PORT", "x")]),
            Err(ConfigError::Port)
        ));
        assert!(matches!(
            read(&[("HANGAR_BACKUP_BIND", "x")]),
            Err(ConfigError::Bind)
        ));
        assert!(matches!(
            read(&[("HANGAR_BACKUP_PUBLIC_URL", "http://nas:1")]),
            Err(ConfigError::PublicUrl(_))
        ));
        let config = read(&[("HANGAR_BACKUP_PUBLIC_URL", "https://nas/")]).unwrap();
        assert_eq!(config.public_url.as_deref(), Some("https://nas"));
        assert!(matches!(
            read(&[("HANGAR_BACKUP_TRUSTED_PROXIES", "10.0.0.0/33")]),
            Err(ConfigError::TrustedProxies(_))
        ));
    }

    #[test]
    fn the_copy_lies_outside_the_store() {
        let root = crate::place::place("copy-folder");
        for folder in ["data/copy", "config", "copy"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let is_inside = |copy: &str| {
            let path = |name: &str| root.join(name).to_str().unwrap().to_owned();
            read(&[
                ("HANGAR_BACKUP_DATA", &path("data")),
                ("HANGAR_BACKUP_CONFIG", &path("config")),
            ])
            .unwrap()
            .copy_at(root.join(copy))
            .open()
            .is_err_and(|error| Inside::is(&error))
        };
        for inside in ["data", "data/copy", "config", "copy/../data"] {
            assert!(is_inside(inside), "{inside}");
        }
        assert!(!is_inside("copy"));
        assert!(!is_inside("not-plugged-in"));
    }

    #[test]
    fn trusted_proxies_are_the_private_networks_unless_set() {
        assert_eq!(
            read(&[]).unwrap().trusted_proxies,
            TrustedProxies::default()
        );
        let none = read(&[("HANGAR_BACKUP_TRUSTED_PROXIES", "none")]).unwrap();
        assert_eq!(none.trusted_proxies, TrustedProxies::none());
        let one = read(&[("HANGAR_BACKUP_TRUSTED_PROXIES", "203.0.113.7")]).unwrap();
        assert!(one.trusted_proxies.contains("203.0.113.7".parse().unwrap()));
        assert!(!one.trusted_proxies.contains("10.0.0.1".parse().unwrap()));
    }

    #[test]
    fn behind_a_proxy_in_the_network_the_default_proxies_are_named() {
        let off = ("HANGAR_BACKUP_TLS", "off");
        let open = ("HANGAR_BACKUP_BIND", "0.0.0.0");
        let url = ("HANGAR_BACKUP_PUBLIC_URL", "https://nas");
        let proxy = ("HANGAR_BACKUP_TRUSTED_PROXIES", "172.18.0.2");
        let warned = |settings: &[(&str, &str)]| read(settings).unwrap().trusts_the_whole_network();
        assert!(warned(&[off, open, url]));
        assert!(!warned(&[off, open, url, proxy]));
        assert!(!warned(&[
            off,
            open,
            url,
            ("HANGAR_BACKUP_TRUSTED_PROXIES", "none")
        ]));
        assert!(!warned(&[off]), "only this machine reaches the port");
        assert!(!warned(&[open]), "with TLS of its own nobody is believed");
    }
}
