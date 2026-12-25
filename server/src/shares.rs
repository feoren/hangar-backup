//! Links to one file or folder of a backup for somebody without an account. Whoever has the token, and
//! the password if there is one, may have it, until it expires, is used up or taken back, or the
//! backup is gone. The database keeps only a hash of the token, and the rest sealed, as the names of
//! files stand nowhere else in it.

use std::time::Duration;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error as HashError, PasswordHasher as _, PasswordVerifier as _};
use argon2::Argon2;

use base64::prelude::{Engine as _, BASE64_URL_SAFE_NO_PAD};
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::share::{
    NewShare, Share, ShareRequest, SharedFile, MAX_SHARES, MAX_SHARE_DOWNLOADS, MAX_SHARE_GUESSES,
    MAX_SHARE_HOURS,
};
use hangar_backup_protocol::EntryKind;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::activity::{device_name, note};
use crate::person::Person;
use crate::room::{Place, Room};
use crate::secret::{self, NoRandomness};
use crate::store::{Seal, SealError, Store, StoreError};

const PURPOSE: &str = "share";
const HOUR_MS: i64 = 60 * 60 * 1000;
/// Of a path and a size as they are sealed, far above the longest path.
const MAX_FILE_BYTES: usize = 1024 * 1024;
/// Of a password beside a link. Shorter than anybody's own: it opens one thing for some days, and only
/// for whoever has the link, who gets [`MAX_SHARE_GUESSES`].
const PASSWORD_CHARS: std::ops::RangeInclusive<usize> = 6..=200;
/// Files and folders in one folder behind a link, and what they have together: the server reads that
/// much for a stranger each time. A backup never changes, so asking once is enough.
const MAX_FOLDER_ENTRIES: usize = 100_000;
const MAX_FOLDER_BYTES: u64 = 100 * 1024 * 1024 * 1024;
/// Passwords checked at once, one for each link: every one takes 19 MiB and a processor. Apart from
/// those of whoever signs in, so strangers with a link hold nobody up.
const MAX_CHECKS: usize = 2;
/// So long a check waits for others before it.
const PATIENCE: Duration = Duration::from_secs(3);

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
    #[error("only an ordinary file or a folder of a backup of files can be shared")]
    NotAFile,
    #[error("a folder behind a link has at most 100000 files and folders and 100 GiB")]
    TooLarge,
    #[error("the password of a share has 6 to 200 characters")]
    PasswordLength,
    /// The same for none and for a wrong one, and nothing about what the link is for.
    #[error("this link needs its password")]
    Password,
    #[error("too many passwords are being checked, try again in a moment")]
    Busy,
    #[error("hashing the password: {0}")]
    Hash(HashError),
    #[error("the server is stopping")]
    Stopping,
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
    /// Of a folder that of its files.
    size: u64,
    /// Links from before 0.4.0 know neither of these.
    #[serde(default)]
    folder: bool,
    /// Argon2id. In here so that nobody who only writes to the database can take it off.
    #[serde(default)]
    password: Option<String>,
}

/// A share a right token opened. Only [`Shares::open`] makes one. Without `Debug`, for the path.
pub struct OpenShare {
    pub id: i64,
    pub snapshot: i64,
    pub path: String,
    pub folder: bool,
    size: u64,
    expires_ms: i64,
    downloads_left: Option<u32>,
}

impl OpenShare {
    /// Nothing of where the file was.
    pub fn told(&self) -> SharedFile {
        SharedFile {
            name: match name_of(&self.path) {
                // The whole backup.
                "" => "backup".to_owned(),
                name => name.to_owned(),
            },
            size: self.size,
            folder: self.folder,
            expires_ms: self.expires_ms,
            downloads_left: self.downloads_left,
        }
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// Whether a row of `shares` opens anything at the time `?1`. The trigger in 0024 deletes those
/// whose backup goes. 20 guesses may be 19 and one that is being checked,
/// which must not look like the end to others; the end is [`ENDED`].
macro_rules! is_open {
    () => {
        "(shares.expires_ms > ?1
          AND (shares.max_downloads IS NULL OR shares.downloads < shares.max_downloads)
          AND shares.guesses <= 20)"
    };
}
const _: () = assert!(MAX_SHARE_GUESSES == 20);
/// Stands in `guesses` once the last one was wrong.
const ENDED: u32 = MAX_SHARE_GUESSES + 1;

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
    checks: Room,
}

impl Shares {
    pub fn of(store: &Store) -> Self {
        Self {
            pool: store.pool(),
            seal: store.seal(PURPOSE),
            checks: Room::new(MAX_CHECKS, MAX_CHECKS, 1),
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
        let password = request.password.map(Zeroizing::new);
        let is_short = |password: &Zeroizing<String>| {
            let has = password.chars().count();
            !PASSWORD_CHARS.contains(&has)
        };
        if password.as_ref().is_some_and(is_short) {
            return Err(ShareError::PasswordLength);
        }
        if store.is_image(snapshot).await? {
            return Err(ShareError::NotAFile);
        }
        let entry = store.entry(Person::Admin, snapshot, &request.path).await?;
        let (folder, size) = match entry.kind {
            EntryKind::File { size, .. } => (false, size),
            EntryKind::Directory => (true, folder_size(store, snapshot, &entry.path).await?),
            EntryKind::Symlink { .. } => return Err(ShareError::NotAFile),
        };
        let password = match password {
            Some(password) => Some(self.hash(password).await?),
            None => None,
        };
        let mut random = Zeroizing::new([0; 32]);
        getrandom::fill(random.as_mut()).map_err(|_| NoRandomness)?;
        let token = BASE64_URL_SAFE_NO_PAD.encode(random.as_ref());
        let hash = secret::hash(&token);
        let path = entry.path;
        let file = serde_json::to_vec(&SealedFile {
            path,
            size,
            folder,
            password,
        })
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
            let file = self
                .unseal(&listed.row)
                .inspect_err(|error| eprintln!("error: {error}"))
                .ok()?;
            Some(Share {
                id: listed.row.id,
                snapshot_id: listed.row.run_id,
                device_name: listed.device_name,
                job_name: listed.job_name,
                path: file.path,
                size: file.size,
                folder: file.folder,
                has_password: file.password.is_some(),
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

    /// What a token opens, with its password if it has one. Uses no download up.
    pub async fn open(
        &self,
        token: &str,
        password: Option<Zeroizing<String>>,
        now_ms: i64,
    ) -> Result<OpenShare, ShareError> {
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
        let file = self.unseal(&row)?;
        if let Some(hash) = file.password {
            let is_possible =
                |password: &Zeroizing<String>| PASSWORD_CHARS.contains(&password.chars().count());
            // One that no link can have is not worth the work, nor a guess.
            let password = password.filter(is_possible).ok_or(ShareError::Password)?;
            self.check(row.id, hash, password, now_ms).await?;
        }
        Ok(OpenShare {
            id: row.id,
            snapshot: row.run_id,
            path: file.path,
            folder: file.folder,
            size: file.size,
            expires_ms: row.expires_ms,
            downloads_left: row
                .max_downloads
                .map(|max| max.saturating_sub(row.downloads)),
        })
    }

    /// Whether the password is that of the share. It counts as a wrong one until it was right, so of many
    /// at the same moment no more are checked than are left. Once it is counted it goes on to its end,
    /// whether or not somebody still waits: a right one always comes back, a wrong one never.
    async fn check(
        &self,
        id: i64,
        hash: String,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<(), ShareError> {
        // One at a time for each share, so nobody else changes the count meanwhile.
        let place = self.place(Person::Member(id)).await?;
        let pool = self.pool.clone();
        let checking = async move {
            let checked = check_counted(&pool, id, hash, password, now_ms, place).await;
            // Unless somebody waits, nobody hears of it.
            if let Err(error @ (ShareError::Database(_) | ShareError::Hash(_))) = &checked {
                eprintln!("error: the password of share {id} could not be checked: {error}");
            }
            checked
        };
        match tokio::spawn(checking).await {
            Ok(checked) => checked,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => Err(ShareError::Stopping),
        }
    }

    async fn place(&self, who: Person) -> Result<Place, ShareError> {
        let place = self.checks.take(who, 1, PATIENCE).await;
        place.ok_or(ShareError::Busy)
    }

    async fn hash(&self, password: Zeroizing<String>) -> Result<String, ShareError> {
        let place = self.place(Person::Admin).await?;
        let (hash, _) = hashing(place, move || {
            let hash: PasswordHash = Argon2::default()
                .hash_password(password.as_bytes())
                .map_err(ShareError::Hash)?;
            Ok(hash.to_string())
        })
        .await?;
        Ok(hash)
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

/// With the only place of the share.
async fn check_counted(
    pool: &SqlitePool,
    id: i64,
    hash: String,
    password: Zeroizing<String>,
    now_ms: i64,
    place: Place,
) -> Result<(), ShareError> {
    let counted = sqlx::query(concat!(
        "UPDATE shares SET guesses = guesses + 1 WHERE id = ?2 AND guesses < ?3 AND ",
        is_open!()
    ))
    .bind(now_ms)
    .bind(id)
    .bind(MAX_SHARE_GUESSES)
    .execute(pool)
    .await?
    .rows_affected();
    if counted == 0 {
        // Also a last one that the server was stopped in.
        end_guessed(pool, id).await?;
        return Err(ShareError::Gone);
    }
    let (fits, _place) = hashing(place, move || {
        let hash = PasswordHash::new(&hash).map_err(|error| ShareError::Hash(error.into()))?;
        match Argon2::default().verify_password(password.as_bytes(), &hash) {
            Ok(()) => Ok(true),
            Err(HashError::PasswordInvalid) => Ok(false),
            Err(error) => Err(ShareError::Hash(error)),
        }
    })
    .await?;
    if !fits {
        end_guessed(pool, id).await?;
        return Err(ShareError::Password);
    }
    sqlx::query("UPDATE shares SET guesses = guesses - 1 WHERE id = ? AND guesses > 0")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Ends the share if no guess is left. Only with its place: otherwise the last one may turn out right.
async fn end_guessed(pool: &SqlitePool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE shares SET guesses = ? WHERE id = ? AND guesses = ?")
        .bind(ENDED)
        .bind(id)
        .bind(MAX_SHARE_GUESSES)
        .execute(pool)
        .await?;
    Ok(())
}

/// Off the threads that answer requests. The place goes along: the work goes on when its request is
/// dropped.
async fn hashing<T: Send + 'static>(
    place: Place,
    work: impl FnOnce() -> Result<T, ShareError> + Send + 'static,
) -> Result<(T, Place), ShareError> {
    match tokio::task::spawn_blocking(move || (work(), place)).await {
        Ok((result, place)) => Ok((result?, place)),
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => Err(ShareError::Stopping),
    }
}

/// What the files of a folder have together, unless it is too large for a link.
async fn folder_size(store: &Store, snapshot: i64, folder: &str) -> Result<u64, ShareError> {
    let mut walk = store.walk(snapshot, Some(folder)).await?;
    let (mut entries, mut bytes) = (0, 0_u64);
    while let Some(entry) = walk.next().await? {
        entries += 1;
        if let EntryKind::File { size, .. } = entry.kind {
            bytes = bytes.saturating_add(size);
        }
        if entries > MAX_FOLDER_ENTRIES || bytes > MAX_FOLDER_BYTES {
            return Err(ShareError::TooLarge);
        }
    }
    Ok(bytes)
}
