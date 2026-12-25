//! Links to one file of a backup for somebody without an account. Whoever has the token may have the
//! file, until it expires, is used up or taken back, or the backup is gone. The database keeps only
//! a hash of the token, and path and size sealed, as the names of files stand nowhere else in it.

use base64::prelude::{Engine as _, BASE64_URL_SAFE_NO_PAD};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::share::{
    NewShare, Share, ShareRequest, SharedFile, MAX_SHARES, MAX_SHARE_DOWNLOADS, MAX_SHARE_HOURS,
};
use hangar_backup_protocol::EntryKind;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::activity::{device_name, note};
use crate::person::Person;
use crate::secret::{self, NoRandomness};
use crate::store::{Seal, SealError, Store, StoreError};

const PURPOSE: &str = "share";
const HOUR_MS: i64 = 60 * 60 * 1000;
/// Of a path and a size as they are sealed, far above the longest path.
const MAX_FILE_BYTES: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ShareError {
    /// One answer for a wrong token, one that expired, was used up or taken back, and for a backup
    /// or file that is gone: a stranger must not learn which.
    #[error("this link opens nothing (any more)")]
    Gone,
    #[error("there is no such share")]
    Unknown,
    #[error("a share is valid for 1 to 720 hours and for 1 to 100 downloads or any number")]
    Limits,
    #[error("only an ordinary file of a backup of files can be shared")]
    NotAFile,
    #[error("at most 100 shares are open at once")]
    TooMany,
    #[error("what share {0} is for cannot be read")]
    Unreadable(i64),
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error(transparent)]
    Seal(#[from] SealError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Serialize, Deserialize)]
struct SealedFile {
    path: String,
    size: u64,
}

/// A share a right token opened. Only [`Shares::open`] makes one. Without `Debug`, for the path.
pub struct OpenShare {
    pub id: i64,
    pub snapshot: i64,
    pub path: String,
    size: u64,
    expires_ms: i64,
    downloads_left: Option<u32>,
}

impl OpenShare {
    /// Nothing of where the file was.
    pub fn told(&self) -> SharedFile {
        SharedFile {
            name: name_of(&self.path).to_owned(),
            size: self.size,
            folder: false,
            expires_ms: self.expires_ms,
            downloads_left: self.downloads_left,
        }
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// Whether a row of `shares` opens anything at the time `?1`. The trigger in 0024 deletes those
/// whose backup goes.
macro_rules! is_open {
    () => {
        "(shares.expires_ms > ?1
          AND (shares.max_downloads IS NULL OR shares.downloads < shares.max_downloads))"
    };
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    run_id: i64,
    token_hash: Vec<u8>,
    file: Vec<u8>,
    expires_ms: i64,
    downloads: u32,
    max_downloads: Option<u32>,
}

#[derive(sqlx::FromRow)]
struct ListedRow {
    device_name: String,
    job_name: String,
    created_ms: i64,
    #[sqlx(flatten)]
    row: Row,
}

pub struct Shares {
    pool: SqlitePool,
    seal: Seal,
}

impl Shares {
    pub fn of(store: &Store) -> Self {
        Self {
            pool: store.pool(),
            seal: store.seal(PURPOSE),
        }
    }

    /// Bound to its row, so that nobody who only writes to the database can put another file there.
    fn context(token_hash: &[u8]) -> Vec<u8> {
        [PURPOSE.as_bytes(), token_hash].concat()
    }

    fn unseal(&self, row: &Row) -> Result<SealedFile, ShareError> {
        self.seal
            .open(&Self::context(&row.token_hash), &row.file, MAX_FILE_BYTES)
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .ok_or(ShareError::Unreadable(row.id))
    }

    /// By the admin. Reads the file list of the backup.
    pub async fn create(
        &self,
        store: &Store,
        snapshot: i64,
        request: ShareRequest,
        now_ms: i64,
    ) -> Result<NewShare, ShareError> {
        let downloads = request.max_downloads.unwrap_or(1);
        if !(1..=MAX_SHARE_HOURS).contains(&request.valid_hours)
            || !(1..=MAX_SHARE_DOWNLOADS).contains(&downloads)
        {
            return Err(ShareError::Limits);
        }
        let entry = match store.entry(Person::Admin, snapshot, &request.path).await {
            Err(StoreError::ImageSnapshot(_)) => return Err(ShareError::NotAFile),
            entry => entry?,
        };
        let EntryKind::File { size, .. } = entry.kind else {
            return Err(ShareError::NotAFile);
        };
        let mut random = Zeroizing::new([0; 32]);
        getrandom::fill(random.as_mut()).map_err(|_| NoRandomness)?;
        let token = BASE64_URL_SAFE_NO_PAD.encode(random.as_ref());
        let hash = secret::hash(&token);
        let path = entry.path;
        let file = serde_json::to_vec(&SealedFile { path, size })
            .map_err(|error| sqlx::Error::Encode(error.into()))?;
        let file = self.seal.seal(&Self::context(&hash), &file)?;
        let expires_ms = now_ms + i64::from(request.valid_hours) * HOUR_MS;

        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let open: u32 =
            sqlx::query_scalar(concat!("SELECT COUNT(*) FROM shares WHERE ", is_open!()))
                .bind(now_ms)
                .fetch_one(&mut *tx)
                .await?;
        if open >= MAX_SHARES {
            return Err(ShareError::TooMany);
        }
        // It may have been deleted since its list was read.
        let device: Option<i64> =
            sqlx::query_scalar("SELECT device_id FROM runs WHERE id = ? AND has_snapshot = 1")
                .bind(snapshot)
                .fetch_optional(&mut *tx)
                .await?;
        let device = device.ok_or(ShareError::Unknown)?;
        let id = sqlx::query(
            "INSERT INTO shares (token_hash, run_id, file, created_ms, expires_ms, max_downloads)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(hash.as_slice())
        .bind(snapshot)
        .bind(file)
        .bind(now_ms)
        .bind(expires_ms)
        .bind(request.max_downloads)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
        let about = device_name(&mut tx, device).await?;
        let (deed, about) = (Deed::ShareCreated, about.as_deref());
        note(&mut tx, Person::Admin, deed, about, None, now_ms).await?;
        tx.commit().await?;
        Ok(NewShare {
            id,
            token,
            expires_ms,
        })
    }

    /// Newest first, without those that open nothing any more. A damaged one opens nothing either and
    /// must not hide the others.
    pub async fn list(&self, now_ms: i64) -> Result<Vec<Share>, ShareError> {
        let rows: Vec<ListedRow> = sqlx::query_as(concat!(
            "SELECT shares.id, run_id, shares.token_hash, file, created_ms, expires_ms, downloads,
                    max_downloads, devices.name AS device_name,
                    json_extract(settings, '$.name') AS job_name
             FROM shares JOIN runs ON runs.id = run_id JOIN jobs ON jobs.id = job_id
               JOIN devices ON devices.id = runs.device_id
             WHERE ",
            is_open!(),
            " ORDER BY shares.id DESC"
        ))
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await?;
        let shares = rows.into_iter().filter_map(|listed| {
            let SealedFile { path, size } = self
                .unseal(&listed.row)
                .inspect_err(|error| eprintln!("error: {error}"))
                .ok()?;
            Some(Share {
                id: listed.row.id,
                snapshot_id: listed.row.run_id,
                device_name: listed.device_name,
                job_name: listed.job_name,
                path,
                size,
                folder: false,
                has_password: false,
                created_ms: listed.created_ms,
                expires_ms: listed.row.expires_ms,
                downloads: listed.row.downloads,
                max_downloads: listed.row.max_downloads,
            })
        });
        Ok(shares.collect())
    }

    /// By the admin. What is being downloaded through it ends before its next piece.
    pub async fn end(&self, id: i64, now_ms: i64) -> Result<(), ShareError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let run: Option<i64> =
            sqlx::query_scalar("DELETE FROM shares WHERE id = ? RETURNING run_id")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
        let run = run.ok_or(ShareError::Unknown)?;
        let device: i64 = sqlx::query_scalar("SELECT device_id FROM runs WHERE id = ?")
            .bind(run)
            .fetch_one(&mut *tx)
            .await?;
        let about = device_name(&mut tx, device).await?;
        let (deed, about) = (Deed::ShareEnded, about.as_deref());
        note(&mut tx, Person::Admin, deed, about, None, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    /// What a token opens. Uses nothing up and writes nothing.
    pub async fn open(&self, token: &str, now_ms: i64) -> Result<OpenShare, ShareError> {
        let row: Option<Row> = sqlx::query_as(concat!(
            "SELECT id, run_id, token_hash, file, expires_ms, downloads, max_downloads
             FROM shares WHERE token_hash = ?2 AND ",
            is_open!()
        ))
        .bind(now_ms)
        .bind(secret::hash(token).as_slice())
        .fetch_optional(&self.pool)
        .await?;
        let row = row.ok_or(ShareError::Gone)?;
        let SealedFile { path, size } = self.unseal(&row)?;
        Ok(OpenShare {
            id: row.id,
            snapshot: row.run_id,
            path,
            size,
            expires_ms: row.expires_ms,
            downloads_left: row
                .max_downloads
                .map(|max| max.saturating_sub(row.downloads)),
        })
    }

    /// Counts one download, in one statement: of any number at the same moment only as many get
    /// through as are left. Asked right before the answer begins.
    pub async fn count(&self, id: i64, now_ms: i64) -> Result<(), ShareError> {
        let counted = sqlx::query(concat!(
            "UPDATE shares SET downloads = downloads + 1 WHERE id = ?2 AND ",
            is_open!()
        ))
        .bind(now_ms)
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        match counted {
            0 => Err(ShareError::Gone),
            _ => Ok(()),
        }
    }

    /// Whether a download that was counted may go on: the share was not taken back, did not expire,
    /// and its backup is there.
    pub async fn is_valid(&self, id: i64, now_ms: i64) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM shares WHERE id = ? AND expires_ms > ?)")
            .bind(id)
            .bind(now_ms)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn tidy(&self, now_ms: i64) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM shares WHERE expires_ms <= ?")
            .bind(now_ms)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
