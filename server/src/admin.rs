//! The one admin: setting up, password and sessions.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error as HashError, PasswordHasher as _, PasswordVerifier as _};
use argon2::Argon2;
use sqlx::SqlitePool;
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::attempts::BrowserId;
use crate::browsers::KnownBrowsers;
use crate::secret::{self, NoRandomness};

pub const MIN_PASSWORD_CHARS: usize = 10;
const MAX_PASSWORD_BYTES: usize = 1000;
/// A session ends this long after its last use, and in any case this long after signing in.
pub const SESSION_IDLE_MS: i64 = 24 * 60 * 60 * 1000;
pub const SESSION_LIFE_MS: i64 = 30 * SESSION_IDLE_MS;
/// The last use is written down at most this often.
const TOUCH_MS: i64 = 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("the setup code is wrong")]
    WrongCode,
    #[error("the password is wrong")]
    WrongPassword,
    #[error("the password must have at least {MIN_PASSWORD_CHARS} characters")]
    PasswordLength,
    #[error("this server is already set up")]
    AlreadySetUp,
    #[error("this server is not set up yet")]
    NotSetUp,
    #[error("not signed in")]
    SignedOut,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("hashing the password: {0}")]
    Hash(HashError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the server is stopping")]
    Stopping,
}

/// A signed in admin. Only [`Admin::session`] makes one.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    token_hash: [u8; 32],
}

pub struct Admin {
    pool: SqlitePool,
    /// Only while there is no password. New at every start, shown in the server's log.
    setup_code: Mutex<Option<Zeroizing<String>>>,
    /// Argon2 takes 19 MiB and a whole processor; one at a time is enough for one admin.
    hashing: Arc<Semaphore>,
    browsers: KnownBrowsers,
}

impl Admin {
    pub async fn open(pool: SqlitePool, browsers: KnownBrowsers) -> Result<Self, AdminError> {
        let admin = Self {
            pool,
            setup_code: Mutex::default(),
            hashing: Arc::new(Semaphore::new(1)),
            browsers,
        };
        if !admin.is_set_up().await? {
            *admin.code() = Some(secret::typed_code()?);
        }
        Ok(admin)
    }

    fn code(&self) -> MutexGuard<'_, Option<Zeroizing<String>>> {
        self.setup_code
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// For the server's log, until the server is set up.
    pub fn setup_code(&self) -> Option<Zeroizing<String>> {
        self.code().clone()
    }

    async fn password_hash(&self) -> Result<Option<Vec<u8>>, AdminError> {
        Ok(
            sqlx::query_scalar("SELECT value FROM meta WHERE key = 'admin_password'")
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn is_set_up(&self) -> Result<bool, AdminError> {
        Ok(self.password_hash().await?.is_some())
    }

    /// Sets the first password and signs in. The code proves access to the server itself, so
    /// nobody on the network can claim a fresh one.
    pub async fn set_up(
        &self,
        code: &str,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<Zeroizing<String>, AdminError> {
        let Some(expected) = self.setup_code() else {
            return Err(AdminError::AlreadySetUp);
        };
        let matches =
            secret::hash(&secret::normalized(code)) == secret::hash(&secret::normalized(&expected));
        if !matches {
            return Err(AdminError::WrongCode);
        }
        let hash = self.hash(password).await?;
        let inserted = sqlx::query(
            "INSERT INTO meta (key, value) VALUES ('admin_password', ?) ON CONFLICT DO NOTHING",
        )
        .bind(&hash)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Err(AdminError::AlreadySetUp);
        }
        *self.code() = None;
        self.sign_in(&hash, now_ms).await
    }

    /// The new session's token.
    pub async fn log_in(
        &self,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<Zeroizing<String>, AdminError> {
        let hash = self.check_password(password).await?;
        self.sign_in(&hash, now_ms).await
    }

    /// Starts a session, unless the password changed since `password_hash` was read.
    async fn sign_in(
        &self,
        password_hash: &[u8],
        now_ms: i64,
    ) -> Result<Zeroizing<String>, AdminError> {
        let token = secret::token()?;
        sqlx::query("DELETE FROM sessions WHERE created_ms <= ? OR last_used_ms <= ?")
            .bind(now_ms - SESSION_LIFE_MS)
            .bind(now_ms - SESSION_IDLE_MS)
            .execute(&self.pool)
            .await?;
        let inserted = sqlx::query(
            "INSERT INTO sessions (token_hash, created_ms, last_used_ms)
             SELECT ?1, ?2, ?2 FROM meta WHERE key = 'admin_password' AND value = ?3",
        )
        .bind(secret::hash(&token).as_slice())
        .bind(now_ms)
        .bind(password_hash)
        .execute(&self.pool)
        .await?
        .rows_affected();
        (inserted == 1)
            .then_some(token)
            .ok_or(AdminError::WrongPassword)
    }

    pub async fn session(&self, token: &str, now_ms: i64) -> Result<Session, AdminError> {
        let token_hash = secret::hash(token);
        let last_used_ms: i64 = sqlx::query_scalar(
            "SELECT last_used_ms FROM sessions
             WHERE token_hash = ? AND created_ms > ? AND last_used_ms > ?",
        )
        .bind(token_hash.as_slice())
        .bind(now_ms - SESSION_LIFE_MS)
        .bind(now_ms - SESSION_IDLE_MS)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AdminError::SignedOut)?;
        if now_ms - last_used_ms > TOUCH_MS {
            sqlx::query("UPDATE sessions SET last_used_ms = ? WHERE token_hash = ?")
                .bind(now_ms)
                .bind(token_hash.as_slice())
                .execute(&self.pool)
                .await?;
        }
        Ok(Session { token_hash })
    }

    pub async fn log_out(&self, session: Session) -> Result<(), AdminError> {
        sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
            .bind(session.token_hash.as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Ends every other session and every open invite: whoever knew the old password is out.
    pub async fn change_password(
        &self,
        session: Session,
        old: Zeroizing<String>,
        new: Zeroizing<String>,
    ) -> Result<(), AdminError> {
        check_length(&new)?;
        let old_hash = self.check_password(old).await?;
        let new_hash = self.hash(new).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let changed =
            sqlx::query("UPDATE meta SET value = ? WHERE key = 'admin_password' AND value = ?")
                .bind(new_hash)
                .bind(old_hash)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        if changed == 0 {
            return Err(AdminError::WrongPassword);
        }
        sqlx::query("DELETE FROM sessions WHERE token_hash <> ?")
            .bind(session.token_hash.as_slice())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM invites").execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// For whoever lost the password but has access to the server itself: back to the setup.
    /// Devices and backups stay.
    pub async fn forget_password(&self) -> Result<(), AdminError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM meta WHERE key = 'admin_password'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM sessions")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM invites").execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn recovery_key_saved(&self) -> Result<bool, AdminError> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'recovery_key_saved')",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    pub async fn set_recovery_key_saved(&self) -> Result<(), AdminError> {
        sqlx::query(
            "INSERT INTO meta (key, value) VALUES ('recovery_key_saved', x'01')
             ON CONFLICT DO NOTHING",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The cookie for a browser that has just shown the right password; `None` before the setup.
    pub async fn browser_cookie(&self) -> Result<Option<String>, AdminError> {
        match self.password_hash().await? {
            Some(hash) => Ok(Some(self.browsers.issue(&hash)?)),
            None => Ok(None),
        }
    }

    /// The browser the first of these cookies names that was signed for the password there is
    /// now. Another site can set a cookie of the same name that comes first; it must not hide the
    /// real one.
    pub async fn known_browser(&self, cookies: &[&str]) -> Result<Option<BrowserId>, AdminError> {
        if cookies.is_empty() {
            return Ok(None);
        }
        let Some(hash) = self.password_hash().await? else {
            return Ok(None);
        };
        Ok(cookies
            .iter()
            .find_map(|cookie| self.browsers.check(cookie, &hash)))
    }

    /// The stored hash the password fits.
    pub async fn check_password(&self, password: Zeroizing<String>) -> Result<Vec<u8>, AdminError> {
        let stored = self.password_hash().await?.ok_or(AdminError::NotSetUp)?;
        if password.len() > MAX_PASSWORD_BYTES {
            return Err(AdminError::WrongPassword);
        }
        self.hashing_work(move || {
            let text =
                str::from_utf8(&stored).map_err(|_| AdminError::Hash(HashError::Internal))?;
            let hash = PasswordHash::new(text).map_err(|error| AdminError::Hash(error.into()))?;
            match Argon2::default().verify_password(password.as_bytes(), &hash) {
                Ok(()) => Ok(stored),
                Err(HashError::PasswordInvalid) => Err(AdminError::WrongPassword),
                Err(error) => Err(AdminError::Hash(error)),
            }
        })
        .await
    }

    async fn hash(&self, password: Zeroizing<String>) -> Result<Vec<u8>, AdminError> {
        check_length(&password)?;
        self.hashing_work(move || {
            let hash: PasswordHash = Argon2::default()
                .hash_password(password.as_bytes())
                .map_err(AdminError::Hash)?;
            Ok(hash.to_string().into_bytes())
        })
        .await
    }

    async fn hashing_work(
        &self,
        work: impl FnOnce() -> Result<Vec<u8>, AdminError> + Send + 'static,
    ) -> Result<Vec<u8>, AdminError> {
        let one = self
            .hashing
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| AdminError::Stopping)?;
        // The permit goes along: the work goes on when its request is dropped.
        let work = move || {
            let _one = one;
            work()
        };
        match tokio::task::spawn_blocking(work).await {
            Ok(result) => result,
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(_) => Err(AdminError::Stopping),
        }
    }
}

fn check_length(password: &str) -> Result<(), AdminError> {
    let long_enough = password.chars().count() >= MIN_PASSWORD_CHARS;
    (long_enough && password.len() <= MAX_PASSWORD_BYTES)
        .then_some(())
        .ok_or(AdminError::PasswordLength)
}
