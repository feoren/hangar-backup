//! The second factor for signing in: codes of an app on the phone (TOTP, RFC 6238, with SHA-1, six
//! digits and 30 seconds, the only form every app knows) and recovery codes for a lost phone.
//!
//! The secret rests sealed with the master key, recovery codes only as keyed hashes. Each code
//! works once: of the app's codes the step of the last one is kept, a recovery code is deleted.

use std::sync::{Mutex, MutexGuard, PoisonError};

use aws_lc_rs::hmac as sha1_hmac;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use sqlx::SqlitePool;
use zeroize::Zeroizing;

use crate::secret::{self, NoRandomness};
use crate::store::{Seal, SealError, Store};

const STEP_MS: i64 = 30 * 1000;
/// Clocks differ: one step before and one after count as well.
const TOLERANCE: i64 = 1;
const DIGITS: usize = 6;
/// What RFC 4226 recommends for SHA-1.
const SECRET_BYTES: usize = 20;
const RECOVERY_CODES: usize = 10;
/// Between showing the secret and the first code from the app.
const BEGUN_MS: i64 = 15 * 60 * 1000;
const PURPOSE: &str = "second-factor";
const ISSUER: &str = "Hangar%20Backup";

type Secret = Zeroizing<Vec<u8>>;

#[derive(Debug, thiserror::Error)]
pub enum FactorError {
    #[error("the password is right; the code of the second factor is missing")]
    CodeNeeded,
    #[error("the code is wrong or was used before")]
    Code,
    #[error("the second factor is on already")]
    AlreadyOn,
    #[error("start again: the secret was shown too long ago")]
    NotBegun,
    #[error("the second factor cannot be read; `reset-password` takes it away")]
    Unreadable,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("encrypting the second factor: {0}")]
    Seal(#[from] SealError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

struct Begun {
    secret: Secret,
    at_ms: i64,
}

pub struct SecondFactors {
    pool: SqlitePool,
    seal: Seal,
    mac_key: Zeroizing<[u8; 32]>,
    /// Shown to the admin and not confirmed yet. A restart drops it.
    begun: Mutex<Option<Begun>>,
}

impl SecondFactors {
    pub fn of(store: &Store) -> Self {
        Self {
            pool: store.pool(),
            seal: store.seal(PURPOSE),
            mac_key: store.mac_key(PURPOSE),
            begun: Mutex::default(),
        }
    }

    fn begun(&self) -> MutexGuard<'_, Option<Begun>> {
        self.begun.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The recovery codes left; `None` while the second factor is off.
    pub async fn codes_left(&self) -> Result<Option<u32>, FactorError> {
        Ok(
            sqlx::query_scalar("SELECT (SELECT count(*) FROM recovery_codes) FROM second_factor")
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// Uses the code up. `false` when the second factor is off and nothing was asked for.
    pub async fn check(&self, code: Option<&str>, now_ms: i64) -> Result<bool, FactorError> {
        let sealed: Option<Vec<u8>> = sqlx::query_scalar("SELECT sealed_key FROM second_factor")
            .fetch_optional(&self.pool)
            .await?;
        let Some(sealed) = sealed else {
            return Ok(false);
        };
        let code = code.map(secret::normalized).unwrap_or_default();
        if code.is_empty() {
            return Err(FactorError::CodeNeeded);
        }
        let used = if is_app_code(&code) {
            let secret = self
                .seal
                .open(PURPOSE.as_bytes(), &sealed, SECRET_BYTES)
                .map(Zeroizing::new)
                .ok_or(FactorError::Unreadable)?;
            let Some(step) = step_of(&secret, &code, now_ms) else {
                return Err(FactorError::Code);
            };
            sqlx::query("UPDATE second_factor SET last_step = ?1 WHERE last_step < ?1")
                .bind(step)
                .execute(&self.pool)
        } else {
            let hash = self.recovery_hash(&code);
            sqlx::query("DELETE FROM recovery_codes WHERE code_hash = ?")
                .bind(hash)
                .execute(&self.pool)
        };
        match used.await?.rows_affected() {
            0 => Err(FactorError::Code),
            _ => Ok(true),
        }
    }

    /// A new secret, in base32. It counts from [`SecondFactors::confirm`] on.
    pub async fn begin(&self, now_ms: i64) -> Result<Zeroizing<String>, FactorError> {
        if self.codes_left().await?.is_some() {
            return Err(FactorError::AlreadyOn);
        }
        let mut secret = Zeroizing::new(vec![0; SECRET_BYTES]);
        getrandom::fill(&mut secret).map_err(|_| NoRandomness)?;
        let text = base32(&secret);
        *self.begun() = Some(Begun {
            secret,
            at_ms: now_ms,
        });
        Ok(text)
    }

    /// Turns it on, once a code shows that the app has the secret. The answer are the recovery
    /// codes. Every session but `keep` and every open invite ends: the password alone was enough for
    /// them.
    pub async fn confirm(
        &self,
        code: &str,
        keep: &[u8; 32],
        now_ms: i64,
    ) -> Result<Vec<Zeroizing<String>>, FactorError> {
        let secret = self
            .begun()
            .as_ref()
            .filter(|begun| (begun.at_ms..begun.at_ms + BEGUN_MS).contains(&now_ms))
            .map(|begun| begun.secret.clone())
            .ok_or(FactorError::NotBegun)?;
        let code = secret::normalized(code);
        let step = step_of(&secret, &code, now_ms).ok_or(FactorError::Code)?;
        let mut codes = Vec::with_capacity(RECOVERY_CODES);
        for _ in 0..RECOVERY_CODES {
            codes.push(secret::typed_code()?);
        }
        let sealed = self.seal.seal(PURPOSE.as_bytes(), &secret)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let inserted = sqlx::query(
            "INSERT INTO second_factor (id, sealed_key, last_step) VALUES (1, ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(sealed)
        .bind(step)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Err(FactorError::AlreadyOn);
        }
        sqlx::query("DELETE FROM recovery_codes")
            .execute(&mut *tx)
            .await?;
        for code in &codes {
            sqlx::query("INSERT INTO recovery_codes (code_hash) VALUES (?)")
                .bind(self.recovery_hash(&secret::normalized(code)))
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("DELETE FROM sessions WHERE token_hash <> ?")
            .bind(keep.as_slice())
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM invites").execute(&mut *tx).await?;
        tx.commit().await?;
        *self.begun() = None;
        Ok(codes)
    }

    pub async fn remove(&self) -> Result<(), FactorError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        remove(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }

    fn recovery_hash(&self, normalized: &str) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.mac_key.as_ref())
            .expect("HMAC takes a key of any length");
        mac.update(b"hangar-backup/recovery-code/v1");
        mac.update(normalized.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
}

pub async fn remove(tx: &mut sqlx::SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM second_factor")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM recovery_codes")
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// For a QR code (the Key URI format of Google Authenticator, which the other apps read as well).
pub fn uri(secret: &str) -> String {
    format!("otpauth://totp/{ISSUER}:admin?secret={secret}&issuer={ISSUER}")
}

fn is_app_code(normalized: &str) -> bool {
    normalized.len() == DIGITS && normalized.bytes().all(|byte| byte.is_ascii_digit())
}

/// The step whose code this is.
fn step_of(secret: &[u8], code: &str, now_ms: i64) -> Option<i64> {
    let now = now_ms.div_euclid(STEP_MS);
    // The latest first: it uses up the earlier ones.
    (now - TOLERANCE..=now + TOLERANCE)
        .rev()
        .find(|step| secret::hash(&app_code(secret, *step)) == secret::hash(code))
}

/// RFC 4226, section 5.3, with the step as its counter.
fn app_code(secret: &[u8], step: i64) -> String {
    let key = sha1_hmac::Key::new(sha1_hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = sha1_hmac::sign(&key, &step.to_be_bytes());
    let tag = tag.as_ref();
    let offset = usize::from(tag[tag.len() - 1] & 0x0f);
    let number = tag[offset..offset + 4]
        .iter()
        .fold(0u32, |number, byte| (number << 8) | u32::from(*byte));
    format!("{:06}", (number & 0x7fff_ffff) % 1_000_000)
}

/// RFC 4648 without padding.
fn base32(bytes: &[u8]) -> Zeroizing<String> {
    const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut text = Zeroizing::new(String::with_capacity(bytes.len().div_ceil(5) * 8));
    for group in bytes.chunks(5) {
        let mut number = 0u64;
        for index in 0..5 {
            number = (number << 8) | u64::from(group.get(index).copied().unwrap_or(0));
        }
        for letter in 0..(group.len() * 8).div_ceil(5) {
            let index = (number >> (35 - 5 * letter)) & 31;
            text.push(char::from(LETTERS[index as usize]));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The SHA-1 rows of RFC 6238, appendix B, cut to six digits.
    #[test]
    fn the_codes_are_those_of_the_standard() {
        let secret = b"12345678901234567890";
        for (seconds, code) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(app_code(secret, seconds / 30), code);
            let step = Some(seconds / 30);
            for off in [-30, 0, 30] {
                assert_eq!(step_of(secret, code, (seconds + off) * 1000), step);
            }
            assert_eq!(step_of(secret, code, (seconds + 60) * 1000), None);
        }
    }

    #[test]
    fn base32_is_that_of_the_standard() {
        for (bytes, text) in [
            ("", ""),
            ("f", "MY"),
            ("fo", "MZXQ"),
            ("foo", "MZXW6"),
            ("foob", "MZXW6YQ"),
            ("fooba", "MZXW6YTB"),
            ("foobar", "MZXW6YTBOI"),
        ] {
            assert_eq!(base32(bytes.as_bytes()).as_str(), text);
        }
    }
}
