//! What must not be forgotten with the database: the lock period, and which devices lost their
//! access. An older copy of the database, or one made anew from the manifests, would otherwise let
//! backups go early and an old token in again.
//!
//! One encrypted file beside the database says both. It is written before the database commits, so
//! after a crash it may say more than the database, and what is safer counts.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::people::Deed;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::key::MasterKey;
use super::lock::{self, Period};
use super::seal::Seal;
use super::{blocking, files, folder_error, runs, Db, ObjectError, Store, StoreError};
use crate::activity::note;
use crate::clock::now_ms;
use crate::person::Person;

pub(super) const SAFEGUARDS_FILE: &str = "safeguards";
const PURPOSE: &str = "safeguards";
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Safeguards {
    period: Period,
    detached: Vec<Detached>,
}

/// A number may be given again after the database was lost, but not at the same time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
struct Detached {
    id: i64,
    enrolled_ms: i64,
    detached_ms: i64,
}

pub(super) struct SafeguardsFile {
    path: PathBuf,
    seal: Seal,
}

impl SafeguardsFile {
    pub fn new(data: &Path, key: &MasterKey) -> Self {
        Self {
            path: data.join(SAFEGUARDS_FILE),
            seal: Seal::new(key, PURPOSE),
        }
    }

    /// `None` when there is none. One that cannot be read is told and counts as none: it must not
    /// keep the server from starting.
    fn read(&self) -> Result<Option<Safeguards>, StoreError> {
        let sealed = match fs::read(&self.path) {
            Ok(sealed) => sealed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(folder_error(&self.path)(error)),
        };
        let read = self
            .seal
            .open(PURPOSE.as_bytes(), &sealed, MAX_BYTES)
            .and_then(|plain| serde_json::from_slice(&plain).ok());
        if read.is_none() {
            eprintln!(
                "warning: {} is damaged; look at the lock period and at the devices whose access \
                 you took away",
                self.path.display()
            );
        }
        Ok(read)
    }

    fn write(&self, safeguards: &Safeguards) -> Result<(), StoreError> {
        let plain =
            serde_json::to_vec(safeguards).map_err(|error| ObjectError::Io(error.into()))?;
        let sealed = self.seal.seal(PURPOSE.as_bytes(), &plain);
        let sealed = sealed.map_err(ObjectError::from)?;
        let temporary = self.path.with_added_extension("new");
        files::remove_if_there(&temporary)
            .and_then(|()| files::write_durably(&temporary, &self.path, &sealed))
            .map_err(folder_error(&self.path))
    }
}

impl Db {
    async fn safeguards(tx: &mut SqliteConnection) -> Result<Safeguards, StoreError> {
        Ok(Safeguards {
            period: lock::stored(&mut *tx).await?,
            detached: sqlx::query_as(
                "SELECT id, enrolled_ms, detached_ms FROM devices
                 WHERE detached_ms IS NOT NULL ORDER BY id",
            )
            .fetch_all(tx)
            .await?,
        })
    }

    /// Brings the database and the file beside it together again, each time the server starts and
    /// after the database was made anew. `clock_ms` is that of the lock period.
    pub(super) async fn apply_safeguards(
        &self,
        file: &Arc<SafeguardsFile>,
        clock_ms: i64,
    ) -> Result<(), StoreError> {
        let read = file.clone();
        let written = blocking(move || read.read()).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let known = Self::safeguards(&mut tx).await?;
        if let Some(written) = &written {
            let period = known.period.safest(written.period, clock_ms);
            if period != known.period {
                lock::store(&mut tx, period, true).await?;
            }
            for device in &written.detached {
                let attached: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM devices
                     WHERE id = ? AND enrolled_ms = ? AND detached_ms IS NULL)",
                )
                .bind(device.id)
                .bind(device.enrolled_ms)
                .fetch_one(&mut *tx)
                .await?;
                if attached {
                    cut_off(&mut tx, device.id, device.detached_ms).await?;
                }
            }
        }
        let now = Self::safeguards(&mut tx).await?;
        // A server that never had any of it needs no file.
        if written.as_ref().unwrap_or(&Safeguards::default()) != &now {
            let file = file.clone();
            // A full disk must not keep the server from starting; the next start tries again.
            if let Err(error) = blocking(move || file.write(&now)).await {
                eprintln!("error: writing down the lock period beside the database: {error}");
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

impl Store {
    /// As they are in this transaction, which is to be committed right after.
    pub(super) async fn write_safeguards(
        &self,
        tx: &mut SqliteConnection,
    ) -> Result<(), StoreError> {
        let safeguards = Db::safeguards(tx).await?;
        let file = self.safeguards.clone();
        blocking(move || file.write(&safeguards)).await
    }

    /// Ends the access of a device for good: its token is worth nothing any more, its jobs are off,
    /// what it backs up right now is cancelled. Its backups stay. The same again is fine.
    pub async fn detach(&self, device: i64) -> Result<(), StoreError> {
        let mut tx = self.db.pool.begin_with("BEGIN IMMEDIATE").await?;
        let found: Option<(String, bool)> =
            sqlx::query_as("SELECT name, detached_ms IS NOT NULL FROM devices WHERE id = ?")
                .bind(device)
                .fetch_optional(&mut *tx)
                .await?;
        let (name, detached) = found.ok_or(StoreError::NoDevice(device))?;
        if detached {
            return Ok(());
        }
        let now_ms = now_ms();
        let ended = cut_off(&mut tx, device, now_ms).await?;
        let deed = Deed::DeviceDetached;
        note(&mut tx, Person::Admin, deed, Some(&name), None, now_ms).await?;
        self.write_safeguards(&mut tx).await?;
        tx.commit().await?;
        self.lists().retain(|run, _| !ended.contains(run));
        Ok(())
    }
}

/// Names the runs that ended with it.
async fn cut_off(
    tx: &mut SqliteConnection,
    device: i64,
    detached_ms: i64,
) -> Result<Vec<i64>, StoreError> {
    // The hash of the token stays: manifests tell by it which device they are of. Without a target
    // nobody offers it a newer agent, without features nobody asks it for anything.
    sqlx::query(
        "UPDATE devices SET detached_ms = ?, features = '', target = NULL, wake = 0,
           pause_since_ms = NULL, pause_until_ms = NULL, paused_by = NULL,
           config_revision = config_revision + 1
         WHERE id = ?",
    )
    .bind(detached_ms)
    .bind(device)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.enabled', json('false'))
         WHERE device_id = ?",
    )
    .bind(device)
    .execute(&mut *tx)
    .await?;
    Ok(runs::cancel_all(tx, device).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_counts_as_none() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/server")
            .join(std::process::id().to_string())
            .join("safeguards");
        fs::create_dir_all(&folder).unwrap();
        let file = SafeguardsFile::new(&folder, &MasterKey::generate().unwrap());
        assert_eq!(file.read().unwrap(), None);
        let safeguards = Safeguards {
            period: Period::default(),
            detached: vec![Detached {
                id: 7,
                enrolled_ms: 1,
                detached_ms: 2,
            }],
        };
        for _ in 0..2 {
            file.write(&safeguards).unwrap();
        }
        assert_eq!(file.read().unwrap().as_ref(), Some(&safeguards));
        let other = SafeguardsFile::new(&folder, &MasterKey::generate().unwrap());
        assert_eq!(other.read().unwrap(), None);
        fs::write(folder.join(SAFEGUARDS_FILE), b"nothing").unwrap();
        assert_eq!(file.read().unwrap(), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
