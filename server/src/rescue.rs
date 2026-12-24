//! The boot stick: a code that works once opens a session, which reads the images of one computer
//! and nothing else. It lasts a day, longer while image data is read. The database keeps only hashes of both.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::disk::{
    DiskId, RescueCode, RescueImage, RescueImages, RescueKey, RescueResult, RescueSession,
    RescueToken, RESCUE_CODE_MS, RESCUE_HALF_BYTES, RESCUE_SESSION_MAX_MS, RESCUE_SESSION_MS,
};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::people::Deed;
use hangar_backup_protocol::{ChunkId, Fingerprint};
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::activity::{device_name, note, note_stick};
use crate::commands::Commands;
use crate::confirmed::Confirmed;
use crate::jobs::JobsError;
use crate::names::from_json;
use crate::person::Person;
use crate::restores::{chunks_of_image, RestoreError};
use crate::secret::{self, NoRandomness};
use crate::store::Store;

#[derive(Debug, thiserror::Error)]
pub enum RescueError {
    /// One answer for all: whoever guesses must not learn which.
    #[error("the rescue code is wrong, used or older than an hour")]
    Code,
    /// The password, the second factor or the session changed while it was asked for.
    #[error("the password is wrong")]
    Unconfirmed,
    #[error("the access of the boot stick is over or not known")]
    Token,
    #[error("there is no such device")]
    Unknown,
    #[error("the device has no image that a boot stick could write back")]
    NoImages,
    #[error("the disk that was written has no valid serial number or size")]
    Disk,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error(transparent)]
    Jobs(#[from] JobsError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

/// A session and the computer whose images it reads. Only [`Rescue::authenticate`] makes one.
#[derive(Debug, Clone, Copy)]
pub struct Stick {
    pub(crate) session: i64,
    pub(crate) device: i64,
}

/// The chunks of the page a stick is at. It goes through one page after the other, so one is enough.
struct ReadPage {
    session: i64,
    snapshot: i64,
    page: u32,
    chunks: Arc<HashSet<ChunkId>>,
}

pub struct Rescue {
    pool: SqlitePool,
    /// The device and the session of whoever asked for anything since the server started.
    seen: Mutex<HashSet<(i64, i64)>>,
    /// By device.
    pages: Mutex<HashMap<i64, ReadPage>>,
    /// The sessions that were ended; cuts off what they ask for right now. No number is given twice.
    pub ended: watch::Sender<HashSet<i64>>,
}

impl Rescue {
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            seen: Mutex::default(),
            pages: Mutex::default(),
            ended: watch::Sender::default(),
        }
    }

    /// Whether there is anything a stick could do for the device. Also for one whose access was taken
    /// away: its backups are still there.
    pub async fn require_images(&self, device: i64) -> Result<(), RescueError> {
        let mut connection = self.pool.acquire().await?;
        require_images(&mut connection, device).await
    }

    /// Makes the code and ends what an earlier one opened. [`RescueError::Unconfirmed`] when what the
    /// admin has shown for it does not count any more.
    pub async fn make_code(
        &self,
        commands: &Commands,
        confirmed: &Confirmed,
        device: i64,
        certificate: Option<&Fingerprint>,
        now_ms: i64,
    ) -> Result<RescueCode, RescueError> {
        let mut random = Zeroizing::new([0; RESCUE_HALF_BYTES]);
        getrandom::fill(random.as_mut()).map_err(|_| NoRandomness)?;
        let code = RescueKey::new(*random, certificate).code();
        let expires_ms = now_ms + RESCUE_CODE_MS;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !confirmed.holds(&mut tx).await? {
            return Err(RescueError::Unconfirmed);
        }
        require_images(&mut tx, device).await?;
        close(&mut tx, commands, device, now_ms).await?;
        sqlx::query("INSERT INTO rescue_codes (device_id, code_hash, expires_ms) VALUES (?, ?, ?)")
            .bind(device)
            .bind(secret::hash(&code).as_slice())
            .bind(expires_ms)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE devices SET rescue_told = 0 WHERE id = ?")
            .bind(device)
            .execute(&mut *tx)
            .await?;
        note_admin(&mut tx, device, Deed::RescueCode, now_ms).await?;
        tx.commit().await?;
        self.forget(device);
        Ok(RescueCode { code, expires_ms })
    }

    /// Takes a code for a session, for a stick at `address`. The code is worthless afterwards.
    pub async fn begin(
        &self,
        typed: &str,
        address: IpAddr,
        now_ms: i64,
    ) -> Result<RescueSession, RescueError> {
        let key = RescueKey::read(typed).map_err(|_| RescueError::Code)?;
        let code = secret::hash(&Zeroizing::new(key.code()));
        // Only looked for at first: whoever guesses must not hold up those that write.
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM rescue_codes WHERE code_hash = ? AND expires_ms > ?)",
        )
        .bind(code.as_slice())
        .bind(now_ms)
        .fetch_one(&self.pool)
        .await?;
        if !known {
            return Err(RescueError::Code);
        }
        let token = secret::token()?;
        let expires_ms = now_ms + RESCUE_SESSION_MS;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let device: i64 = sqlx::query_scalar(
            "DELETE FROM rescue_codes WHERE code_hash = ? AND expires_ms > ? RETURNING device_id",
        )
        .bind(code.as_slice())
        .bind(now_ms)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(RescueError::Code)?;
        sqlx::query(
            "INSERT INTO rescue_sessions (device_id, token_hash, expires_ms, ends_ms)
             VALUES (?, ?, ?, ?)",
        )
        .bind(device)
        .bind(secret::hash(&token).as_slice())
        .bind(expires_ms)
        .bind(now_ms + RESCUE_SESSION_MAX_MS)
        .execute(&mut *tx)
        .await?;
        let device_name: String =
            sqlx::query_scalar("UPDATE devices SET stick_told = 0 WHERE id = ? RETURNING name")
                .bind(device)
                .fetch_one(&mut *tx)
                .await?;
        let deed = Deed::RescueSession;
        note_stick(&mut tx, deed, Some(&device_name), Some(address), now_ms).await?;
        tx.commit().await?;
        Ok(RescueSession {
            token: RescueToken(token.to_string()),
            expires_ms,
            device_name,
        })
    }

    pub async fn authenticate(&self, token: &str, now_ms: i64) -> Result<Stick, RescueError> {
        let stick = self.session_of(token, now_ms).await?;
        // The first time it is looked for twice. If it ended in between, whoever ended it did not
        // know of it yet and could not cut it off.
        if locked(&self.seen).insert((stick.device, stick.session)) {
            self.session_of(token, now_ms).await?;
        }
        Ok(stick)
    }

    async fn session_of(&self, token: &str, now_ms: i64) -> Result<Stick, RescueError> {
        let row: Option<(i64, i64)> = sqlx::query_as(
            "SELECT id, device_id FROM rescue_sessions WHERE token_hash = ? AND expires_ms > ?",
        )
        .bind(secret::hash(token).as_slice())
        .bind(now_ms)
        .fetch_optional(&self.pool)
        .await?;
        let (session, device) = row.ok_or(RescueError::Token)?;
        Ok(Stick { session, device })
    }

    /// The stick is through and gives its access up.
    pub async fn leave(
        &self,
        commands: &Commands,
        stick: Stick,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM devices WHERE id = ?")
            .bind(stick.device)
            .fetch_optional(&mut *tx)
            .await?;
        let gone = sqlx::query("DELETE FROM rescue_sessions WHERE id = ?")
            .bind(stick.session)
            .execute(&mut *tx)
            .await?;
        if gone.rows_affected() > 0 {
            commands.end_sticks(&mut tx, stick.device, now_ms).await?;
            note_stick(&mut tx, Deed::RescueEnded, name.as_deref(), None, now_ms).await?;
        }
        tx.commit().await?;
        self.forget(stick.device);
        Ok(())
    }

    /// The images of the computer, newest first. The sector size is in the block list, so the first
    /// page of each image of a disk is read; what cannot be read just leaves it out.
    pub async fn images(&self, store: &Store, stick: Stick) -> Result<RescueImages, RescueError> {
        let rows: Vec<(i64, String, i64, i64, Option<String>)> = sqlx::query_as(
            "SELECT runs.id, json_extract(settings, '$.name'), started_ms,
                    COALESCE(json_extract(stats, '$.bytes'), 0),
                    json_extract(settings, '$.image.disk')
             FROM runs JOIN jobs ON jobs.id = job_id
             WHERE runs.device_id = ? AND has_snapshot = 1
               AND json_type(settings, '$.image') IS NOT NULL
             ORDER BY runs.id DESC",
        )
        .bind(stick.device)
        .fetch_all(&self.pool)
        .await?;
        let mut images: Vec<RescueImage> = rows
            .into_iter()
            .map(|(snapshot_id, job_name, started_ms, bytes, disk)| {
                Ok(RescueImage {
                    snapshot_id,
                    job_name,
                    snapshot_at: started_ms / 1000,
                    bytes: bytes.unsigned_abs(),
                    disk: disk.as_deref().map(from_json::<DiskId>).transpose()?,
                    sector: None,
                })
            })
            .collect::<Result<_, sqlx::Error>>()?;
        for image in images.iter_mut().filter(|image| image.disk.is_some()) {
            let first = store.image_page_for(stick.device, image.snapshot_id, 0);
            image.sector = first.await.ok().flatten().and_then(|page| {
                let part = page.parts.first()?;
                part.sector
            });
        }
        Ok(RescueImages { images })
    }

    /// One page of the block list of an image.
    pub async fn page(
        &self,
        store: &Store,
        commands: &Commands,
        stick: Stick,
        snapshot: i64,
        page: u32,
        now_ms: i64,
    ) -> Result<ImagePage, RestoreError> {
        commands.stick_reads(stick, snapshot, now_ms).await?;
        let image = store.image_page_for(stick.device, snapshot, page).await?;
        let image = image.ok_or(RestoreError::NoPage)?;
        self.allow(stick, snapshot, page, &image);
        Ok(image)
    }

    /// A chunk that `page` of the image names.
    #[allow(clippy::too_many_arguments)]
    pub async fn chunk(
        &self,
        store: &Store,
        commands: &Commands,
        stick: Stick,
        snapshot: i64,
        page: u32,
        id: ChunkId,
        now_ms: i64,
    ) -> Result<Vec<u8>, RestoreError> {
        // Asked every time: whoever ends the access ends it at once.
        if !commands.stick_still_reads(stick, snapshot, now_ms).await? {
            return Err(JobsError::Over.into());
        }
        let known = locked(&self.pages)
            .get(&stick.device)
            .filter(|read| {
                (read.session, read.snapshot, read.page) == (stick.session, snapshot, page)
            })
            .map(|read| read.chunks.clone());
        let chunks = match known {
            Some(chunks) => chunks,
            None => {
                let image = store.image_page_for(stick.device, snapshot, page).await?;
                let image = image.ok_or(RestoreError::NotIncluded)?;
                self.allow(stick, snapshot, page, &image)
            }
        };
        if !chunks.contains(&id) {
            return Err(RestoreError::NotIncluded);
        }
        Ok(store.chunk_for(stick.device, id).await?)
    }

    fn allow(
        &self,
        stick: Stick,
        snapshot: i64,
        page: u32,
        image: &ImagePage,
    ) -> Arc<HashSet<ChunkId>> {
        let chunks = Arc::new(chunks_of_image(image));
        let read = ReadPage {
            session: stick.session,
            snapshot,
            page,
            chunks: chunks.clone(),
        };
        locked(&self.pages).insert(stick.device, read);
        chunks
    }

    /// How writing an image back went.
    pub async fn result(
        &self,
        commands: &Commands,
        stick: Stick,
        snapshot: i64,
        result: RescueResult,
        now_ms: i64,
    ) -> Result<(), RescueError> {
        if !result.disk.is_valid() {
            return Err(RescueError::Disk);
        }
        commands
            .stick_result(stick, snapshot, result, now_ms)
            .await?;
        locked(&self.pages).remove(&stick.device);
        Ok(())
    }

    /// Takes the code and the access of a stick back. Fine when there is none.
    pub async fn end(
        &self,
        commands: &Commands,
        device: i64,
        now_ms: i64,
    ) -> Result<(), JobsError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM devices WHERE id = ?)")
            .bind(device)
            .fetch_one(&mut *tx)
            .await?;
        if !known {
            return Err(JobsError::Unknown);
        }
        if close(&mut tx, commands, device, now_ms).await? {
            note_admin(&mut tx, device, Deed::RescueEnded, now_ms).await?;
        }
        tx.commit().await?;
        self.forget(device);
        Ok(())
    }

    /// Cuts off what a stick asks for right now; its session is gone from the database already.
    pub fn forget(&self, device: i64) {
        self.cut_off(|(of, _)| of == device);
    }

    /// The same for every stick.
    pub fn forget_all(&self) {
        self.cut_off(|_| true);
    }

    fn cut_off(&self, goes: impl Fn((i64, i64)) -> bool) {
        let mut gone = HashSet::new();
        locked(&self.seen).retain(|seen| {
            let goes = goes(*seen);
            if goes {
                gone.insert(seen.1);
            }
            !goes
        });
        if gone.is_empty() {
            return;
        }
        locked(&self.pages).retain(|_, read| !gone.contains(&read.session));
        self.ended.send_modify(|ended| ended.extend(gone));
    }

    /// Forgets codes and sessions whose time is up, and ends what was being read with them. Also cuts
    /// off sessions another process ended, which is `reset-password` while the server runs.
    pub async fn tidy(&self, commands: &Commands, now_ms: i64) -> Result<(), JobsError> {
        // Before the sessions are read, so none that begins now is missing among them.
        let seen = locked(&self.seen).clone();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM rescue_codes WHERE expires_ms <= ?")
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM rescue_sessions WHERE expires_ms <= ?")
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
        let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM rescue_sessions")
            .fetch_all(&mut *tx)
            .await?;
        commands.end_lost_sticks(&mut tx, now_ms).await?;
        tx.commit().await?;
        self.cut_off(|of| seen.contains(&of) && !left.contains(&of.1));
        Ok(())
    }
}

async fn require_images(connection: &mut SqliteConnection, device: i64) -> Result<(), RescueError> {
    let images: Option<bool> = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM runs JOIN jobs ON jobs.id = job_id
           WHERE runs.device_id = devices.id AND has_snapshot = 1
             AND json_type(settings, '$.image') IS NOT NULL)
         FROM devices WHERE id = ?",
    )
    .bind(device)
    .fetch_optional(connection)
    .await?;
    images
        .ok_or(RescueError::Unknown)?
        .then_some(())
        .ok_or(RescueError::NoImages)
}

/// `false` when there was neither a code nor a session.
async fn close(
    tx: &mut SqliteConnection,
    commands: &Commands,
    device: i64,
    now_ms: i64,
) -> Result<bool, JobsError> {
    let mut ended = 0;
    for end in [
        "DELETE FROM rescue_codes WHERE device_id = ?",
        "DELETE FROM rescue_sessions WHERE device_id = ?",
    ] {
        let gone = sqlx::query(end).bind(device).execute(&mut *tx).await?;
        ended += gone.rows_affected();
    }
    commands.end_sticks(tx, device, now_ms).await?;
    Ok(ended > 0)
}

/// What the admin does; what the stick does is its own.
async fn note_admin(
    tx: &mut SqliteConnection,
    device: i64,
    deed: Deed,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    let about = device_name(tx, device).await?;
    note(tx, Person::Admin, deed, about.as_deref(), None, now_ms).await
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is a single step, so a panic leaves nothing half done.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
