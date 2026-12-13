//! What the routes share.

use std::time::Duration;

use hangar_backup_protocol::Fingerprint;
use tokio::sync::watch;

use crate::admin::{Admin, AdminError};
use crate::attempts::Attempts;
use crate::config::Config;
use crate::devices::Devices;
use crate::store::Store;

pub struct App {
    pub store: Store,
    pub admin: Admin,
    pub devices: Devices,
    pub attempts: Attempts,
    pub tls: bool,
    pub public_url: Option<String>,
    /// Of the server's own certificate, when it has one.
    pub fingerprint: Option<Fingerprint>,
    /// How long a poll is held open without anything to say.
    pub poll_hold: Duration,
    /// Turns true when the server stops; ends the polls.
    pub stopping: watch::Sender<bool>,
}

impl App {
    pub async fn new(
        store: Store,
        config: &Config,
        fingerprint: Option<Fingerprint>,
    ) -> Result<Self, AdminError> {
        Ok(Self {
            admin: Admin::open(store.pool()).await?,
            devices: Devices::new(store.pool()),
            store,
            attempts: Attempts::default(),
            tls: config.tls,
            public_url: config.public_url.clone(),
            fingerprint,
            poll_hold: Duration::from_secs(25),
            stopping: watch::Sender::new(false),
        })
    }

    /// Whether browsers reach the server encrypted, so the session cookie may insist on it.
    pub fn is_https(&self) -> bool {
        self.tls
            || self
                .public_url
                .as_ref()
                .is_some_and(|url| url.starts_with("https://"))
    }
}
