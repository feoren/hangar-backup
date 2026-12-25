//! A backup, or a folder of it, to take along: a ZIP encrypted with a password that the server forgets as
//! soon as it has made the key. The browser loads the file by itself, so the page asks for it first and
//! gets a ticket: for this session, one file, one GET and a minute.
//!
//! Tickets and keys are kept in memory only: after a restart the page asks for another one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hangar_backup_export::{SealError, Sealer, EXTENSION};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::upkeep::{ExportTicket, MIN_EXPORT_PASSWORD_CHARS};
use sqlx::SqlitePool;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::activity::{device_name, note};
use crate::admin::{AdminError, Session, MAX_PASSWORD_BYTES, MIN_PASSWORD_CHARS};
use crate::archive::Order;
use crate::passwords::is_common;
use crate::secret::{self, NoRandomness};
use crate::store::Store;
use crate::tickets::LIFE_MS;

/// Not loaded yet, altogether; the oldest gives way. Only the admin makes them, one after the other.
const MAX_WAITING: usize = 8;
/// So long one waits for the key of another.
const PATIENCE: Duration = Duration::from_secs(3);

const _: () = assert!(MIN_EXPORT_PASSWORD_CHARS == MIN_PASSWORD_CHARS);

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Password(AdminError),
    #[error("another export is being prepared, try again in a moment")]
    Busy,
    #[error("preparing the export: {0}")]
    Seal(#[from] SealError),
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the server is stopping")]
    Stopping,
}

/// What a ticket is for. Without `Debug`, for the path in it.
pub struct Export {
    pub session: Session,
    pub order: Order,
    /// Of the file, without its ending.
    pub name: String,
    pub sealer: Sealer,
    made_ms: i64,
}

impl Export {
    /// Also over after the clock was set back.
    fn is_open(&self, now_ms: i64) -> bool {
        (self.made_ms..self.made_ms + LIFE_MS).contains(&now_ms)
    }

    pub fn file_name(&self) -> String {
        file_name(&self.name)
    }
}

fn file_name(name: &str) -> String {
    format!("{name}.{EXTENSION}")
}

/// By the hash of the ticket, so how long looking takes tells nothing about one.
type Waiting = HashMap<[u8; 32], Export>;

pub struct Exports {
    pool: SqlitePool,
    waiting: Mutex<Waiting>,
    /// Each key takes 64 MiB and a processor for a moment.
    hashing: Arc<Semaphore>,
}

impl Exports {
    pub fn of(store: &Store) -> Self {
        Self {
            pool: store.pool(),
            waiting: Mutex::default(),
            hashing: Arc::new(Semaphore::new(1)),
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// By the admin. That the order can be packed under this name was asked before.
    pub async fn prepare(
        &self,
        session: Session,
        order: Order,
        name: String,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<ExportTicket, ExportError> {
        check_password(&password).map_err(ExportError::Password)?;
        let one = tokio::time::timeout(PATIENCE, self.hashing.clone().acquire_owned()).await;
        let one = one.map_err(|_| ExportError::Busy)?;
        let one = one.map_err(|_| ExportError::Stopping)?;
        // The permit goes along: the work goes on when its request is dropped.
        let work = move || {
            let _one = one;
            Sealer::new(&password)
        };
        let sealer = match tokio::task::spawn_blocking(work).await {
            Ok(sealer) => sealer?,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => return Err(ExportError::Stopping),
        };
        let ticket = secret::token()?;
        let file_name = file_name(&name);
        let made = Export {
            session,
            order,
            name,
            sealer,
            made_ms: now_ms,
        };
        let mut waiting = self.waiting();
        waiting.retain(|_, one| one.is_open(now_ms));
        if waiting.len() >= MAX_WAITING {
            let oldest = waiting.iter().min_by_key(|(_, one)| one.made_ms);
            if let Some(oldest) = oldest.map(|(hash, _)| *hash) {
                waiting.remove(&oldest);
            }
        }
        waiting.insert(secret::hash(&ticket), made);
        Ok(ExportTicket {
            ticket: ticket.to_string(),
            name: file_name,
        })
    }

    /// What the ticket is for, once. The caller asks whether the session is still good and the browser
    /// has its cookie.
    pub fn redeem(&self, ticket: &str, now_ms: i64) -> Option<Export> {
        let export = self.waiting().remove(&secret::hash(ticket))?;
        export.is_open(now_ms).then_some(export)
    }

    /// Right before the file goes out: no export without its entry.
    pub async fn note(&self, export: &Export, now_ms: i64) -> Result<(), ExportError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let device: Option<i64> = sqlx::query_scalar("SELECT device_id FROM runs WHERE id = ?")
            .bind(export.order.snapshot)
            .fetch_optional(&mut *tx)
            .await?;
        let about = match device {
            Some(device) => device_name(&mut tx, device).await?,
            None => None,
        };
        let (who, about) = (export.session.person(), about.as_deref());
        note(&mut tx, who, Deed::Exported, about, None, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Keys nobody came for do not stay.
    pub fn tidy(&self, now_ms: i64) {
        self.waiting().retain(|_, one| one.is_open(now_ms));
    }
}

/// As for a password of somebody: whoever has the file can guess as long as they like.
fn check_password(password: &str) -> Result<(), AdminError> {
    let long_enough = password.chars().count() >= MIN_EXPORT_PASSWORD_CHARS;
    if !long_enough || password.len() > MAX_PASSWORD_BYTES {
        return Err(AdminError::PasswordLength);
    }
    match is_common(password, None) {
        true => Err(AdminError::PasswordCommon),
        false => Ok(()),
    }
}
