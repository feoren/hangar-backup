//! The second factor for signing in, one for each person: codes of an app on the phone (TOTP, RFC
//! 6238, with SHA-1, six digits and 30 seconds, the only form every app knows) and recovery codes
//! for a lost phone.
//!
//! The secret rests sealed with the master key, recovery codes only as keyed hashes. Each code
//! works once: of the app's codes the step of the last one is kept, a recovery code is deleted.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};

use aws_lc_rs::hmac as sha1_hmac;
use hangar_backup_protocol::people::{Deed, ADMIN_NAME};
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use sqlx::{SqliteConnection, SqlitePool};
use zeroize::Zeroizing;

use crate::activity::note;
use crate::commands::StickRows;
use crate::jobs::JobsError;
use crate::passkeys;
use crate::person::Person;
use crate::secret::{self, NoRandomness};
use crate::store::{Seal, SealError, Store};
use crate::wrong_codes::{self, Line};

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
    /// Seconds to wait.
    #[error("too many wrong codes; wait, use a recovery code, or sign in from a browser you used before")]
    Paused(u64),
    #[error("the second factor is on already")]
    AlreadyOn,
    #[error("start again: the secret was shown too long ago")]
    NotBegun,
    #[error("the session ended in the meantime")]
    SignedOut,
    #[error("the second factor cannot be read; `reset-password` takes it away from the admin, and the admin from a member")]
    Unreadable,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("encrypting the second factor: {0}")]
    Seal(#[from] SealError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("ending what boot sticks read: {0}")]
    Sticks(#[from] JobsError),
}

struct Begun {
    secret: Secret,
    at_ms: i64,
}

impl Begun {
    fn is_open(&self, now_ms: i64) -> bool {
        (self.at_ms..self.at_ms + BEGUN_MS).contains(&now_ms)
    }
}

pub struct SecondFactors {
    pool: SqlitePool,
    seal: Seal,
    mac_key: Zeroizing<[u8; 32]>,
    sticks: StickRows,
    /// Shown and not confirmed yet, one for each person. A restart drops them.
    begun: Mutex<HashMap<Person, Begun>>,
}

impl SecondFactors {
    pub fn of(store: &Store) -> Self {
        Self {
            pool: store.pool(),
            seal: store.seal(PURPOSE),
            mac_key: store.mac_key(PURPOSE),
            sticks: StickRows::of(store),
            begun: Mutex::default(),
        }
    }

    fn begun(&self) -> MutexGuard<'_, HashMap<Person, Begun>> {
        self.begun.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The recovery codes left; `None` while the second factor is off.
    pub async fn codes_left(&self, who: Person) -> Result<Option<u32>, FactorError> {
        Ok(sqlx::query_scalar(
            "SELECT (SELECT count(*) FROM recovery_codes WHERE member_id IS ?1)
             FROM second_factors WHERE member_id IS ?1",
        )
        .bind(who.member_id())
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Uses the code up; wrong ones are counted, see [`crate::wrong_codes`]. `false` when the second factor is off and nothing was asked for.
    pub async fn check(
        &self,
        line: Line,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, FactorError> {
        let who = line.who;
        let sealed: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT sealed_key FROM second_factors WHERE member_id IS ?")
                .bind(who.member_id())
                .fetch_optional(&self.pool)
                .await?;
        let Some(sealed) = sealed else {
            return Ok(false);
        };
        let code = code.map(secret::normalized).unwrap_or_default();
        // One transaction for the count and the code, so many at once are looked at one by one.
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if code.is_empty() {
            wrong_codes::asked(&mut tx, line, now_ms).await?;
            tx.commit().await?;
            return Err(FactorError::CodeNeeded);
        }
        let of_app = is_app_code(&code);
        let used = if of_app {
            if let Some(seconds) = wrong_codes::paused(&mut tx, line, now_ms).await? {
                return Err(FactorError::Paused(seconds));
            }
            let secret = self
                .seal
                .open(&context(who), &sealed, SECRET_BYTES)
                .map(Zeroizing::new)
                .ok_or(FactorError::Unreadable)?;
            // 0 is before every step there was.
            let step = step_of(&secret, &code, now_ms).unwrap_or(0);
            sqlx::query(
                "UPDATE second_factors SET last_step = ?1
                 WHERE member_id IS ?2 AND last_step < ?1 AND ?1 > 0",
            )
            .bind(step)
            .bind(who.member_id())
            .execute(&mut *tx)
        } else {
            let hash = self.recovery_hash(&code);
            sqlx::query("DELETE FROM recovery_codes WHERE code_hash = ? AND member_id IS ?")
                .bind(hash)
                .bind(who.member_id())
                .execute(&mut *tx)
        };
        let right = used.await?.rows_affected() > 0;
        match right {
            true => wrong_codes::succeeded(&mut tx, line).await?,
            false if of_app => wrong_codes::failed(&mut tx, line, now_ms).await?,
            // Too long to be guessed, but whoever tries it knows the password.
            false => wrong_codes::asked(&mut tx, line, now_ms).await?,
        }
        tx.commit().await?;
        right.then_some(true).ok_or(FactorError::Code)
    }

    /// A new secret, in base32. It counts from [`SecondFactors::confirm`] on.
    pub async fn begin(&self, who: Person, now_ms: i64) -> Result<Zeroizing<String>, FactorError> {
        if self.codes_left(who).await?.is_some() {
            return Err(FactorError::AlreadyOn);
        }
        let mut secret = Zeroizing::new(vec![0; SECRET_BYTES]);
        getrandom::fill(&mut secret).map_err(|_| NoRandomness)?;
        let text = base32(&secret);
        let mut begun = self.begun();
        begun.retain(|_, begun| begun.is_open(now_ms));
        begun.insert(
            who,
            Begun {
                secret,
                at_ms: now_ms,
            },
        );
        Ok(text)
    }

    /// Turns it on, once a code shows that the app has the secret. The answer are the recovery
    /// codes. Every session of this person but `keep` ends, for the password alone was enough for
    /// them, and with the admin's every open invite and every access of a boot stick. Nothing changes once `keep` itself is over.
    pub async fn confirm(
        &self,
        who: Person,
        code: &str,
        keep: &[u8; 32],
        now_ms: i64,
    ) -> Result<Vec<Zeroizing<String>>, FactorError> {
        let secret = self
            .begun()
            .get(&who)
            .filter(|begun| begun.is_open(now_ms))
            .map(|begun| begun.secret.clone())
            .ok_or(FactorError::NotBegun)?;
        let code = secret::normalized(code);
        let step = step_of(&secret, &code, now_ms).ok_or(FactorError::Code)?;
        let mut codes = Vec::with_capacity(RECOVERY_CODES);
        for _ in 0..RECOVERY_CODES {
            codes.push(secret::typed_code()?);
        }
        let sealed = self.seal.seal(&context(who), &secret)?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let signed_in: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions WHERE secret_hash = ? AND member_id IS ?)",
        )
        .bind(keep.as_slice())
        .bind(who.member_id())
        .fetch_one(&mut *tx)
        .await?;
        if !signed_in {
            return Err(FactorError::SignedOut);
        }
        let inserted = sqlx::query(
            "INSERT INTO second_factors (member_id, sealed_key, last_step) VALUES (?, ?, ?)
             ON CONFLICT DO NOTHING",
        )
        .bind(who.member_id())
        .bind(sealed)
        .bind(step)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Err(FactorError::AlreadyOn);
        }
        sqlx::query("DELETE FROM recovery_codes WHERE member_id IS ?")
            .bind(who.member_id())
            .execute(&mut *tx)
            .await?;
        for code in &codes {
            sqlx::query("INSERT INTO recovery_codes (code_hash, member_id) VALUES (?, ?)")
                .bind(self.recovery_hash(&secret::normalized(code)))
                .bind(who.member_id())
                .execute(&mut *tx)
                .await?;
        }
        // Whoever knew the password alone could have made one, and would still get in with it.
        passkeys::forget(&mut tx, who).await?;
        self.end_others(&mut tx, who, keep, now_ms).await?;
        note(&mut tx, who, Deed::SecondFactorOn, None, None, now_ms).await?;
        tx.commit().await?;
        self.begun().remove(&who);
        Ok(codes)
    }

    /// Part of the transaction that checked who asks. With the admin's every access of a boot stick
    /// ends, as its code was made under the second factor.
    pub async fn remove(
        &self,
        tx: &mut SqliteConnection,
        who: Person,
        now_ms: i64,
    ) -> Result<(), FactorError> {
        if !remove(&mut *tx, who).await? {
            return Ok(());
        }
        if who == Person::Admin {
            self.end_sticks(&mut *tx, now_ms).await?;
        }
        note(tx, who, Deed::SecondFactorOff, None, None, now_ms).await?;
        Ok(())
    }

    /// Ends every session of a person but `keep`, and with the admin's every open invite.
    pub async fn end_others(
        &self,
        tx: &mut SqliteConnection,
        who: Person,
        keep: &[u8; 32],
        now_ms: i64,
    ) -> Result<(), FactorError> {
        sqlx::query("DELETE FROM sessions WHERE member_id IS ? AND secret_hash <> ?")
            .bind(who.member_id())
            .bind(keep.as_slice())
            .execute(&mut *tx)
            .await?;
        if who == Person::Admin {
            self.end_invites(tx, now_ms).await?;
        }
        Ok(())
    }

    /// Ends every open invite, for devices and for members, every link to a file and every access of a
    /// boot stick: whoever could sign in as the admin before may have made one. The member stays and
    /// needs a new one.
    pub async fn end_invites(
        &self,
        tx: &mut SqliteConnection,
        now_ms: i64,
    ) -> Result<(), FactorError> {
        for end in ["DELETE FROM invites", "DELETE FROM shares"] {
            sqlx::query(end).execute(&mut *tx).await?;
        }
        sqlx::query(
            "UPDATE members SET invite_hash = NULL, invite_expires_ms = NULL
             WHERE invite_hash IS NOT NULL",
        )
        .execute(&mut *tx)
        .await?;
        self.end_sticks(tx, now_ms).await
    }

    /// With what they were reading. [`crate::rescue::Rescue::forget_all`] cuts off the answers that
    /// are on their way.
    async fn end_sticks(&self, tx: &mut SqliteConnection, now_ms: i64) -> Result<(), FactorError> {
        for end in ["DELETE FROM rescue_codes", "DELETE FROM rescue_sessions"] {
            sqlx::query(end).execute(&mut *tx).await?;
        }
        Ok(self.sticks.cancel_all(tx, now_ms).await?)
    }

    fn recovery_hash(&self, normalized: &str) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.mac_key.as_ref())
            .expect("HMAC takes a key of any length");
        mac.update(b"hangar-backup/recovery-code/v1");
        mac.update(normalized.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
}

/// What binds a sealed secret to its person, so none can take the place of another one.
fn context(who: Person) -> Vec<u8> {
    let mut context = PURPOSE.as_bytes().to_vec();
    if let Person::Member(id) = who {
        context.extend(id.to_be_bytes());
    }
    context
}

/// `false` when there was none.
pub async fn remove(tx: &mut SqliteConnection, who: Person) -> Result<bool, sqlx::Error> {
    let removed = sqlx::query("DELETE FROM second_factors WHERE member_id IS ?")
        .bind(who.member_id())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    sqlx::query("DELETE FROM recovery_codes WHERE member_id IS ?")
        .bind(who.member_id())
        .execute(&mut *tx)
        .await?;
    wrong_codes::forget(tx, who).await?;
    Ok(removed > 0)
}

/// For a QR code (the Key URI format of Google Authenticator, which the other apps read as well).
/// `member` is the name the app shows beside the code; `None` for the admin.
pub fn uri(secret: &str, member: Option<&str>) -> String {
    let name = percent_encoded(member.unwrap_or(ADMIN_NAME));
    format!("otpauth://totp/{ISSUER}:{name}?secret={secret}&issuer={ISSUER}")
}

fn percent_encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            // Writing to a string cannot fail.
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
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
    fn the_uri_names_the_person() {
        let admin = "otpauth://totp/Hangar%20Backup:admin?secret=AB&issuer=Hangar%20Backup";
        assert_eq!(uri("AB", None), admin);
        assert!(uri("AB", Some("Zoë & Co"))
            .starts_with("otpauth://totp/Hangar%20Backup:Zo%C3%AB%20%26%20Co?"));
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
