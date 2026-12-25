//! Signing in: the one admin, who sets the server up, and the members ([`crate::members`]) each with
//! a password, a second factor and sessions of their own.
//!
//! A name nobody has, a member who is locked or has no password yet, and a wrong password cannot be
//! told apart: every one of them costs one look into the database and one Argon2id.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error as HashError, PasswordHasher as _, PasswordVerifier as _};
use argon2::Argon2;
use hangar_backup_protocol::people::{Deed, ADMIN_NAME};
use hangar_backup_protocol::watch::{RecoveryCodes, SecondFactor, SecondFactorSecret};
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::activity::note;
use crate::attempts::BrowserId;
use crate::browsers::KnownBrowsers;
use crate::clock::now_ms;
use crate::confirmed::Confirmed;
use crate::members::name_key;
use crate::passkeys;
use crate::passwords::is_common;
use crate::person::Person;
use crate::second_factor::{self, FactorError, SecondFactors};
use crate::secret::{self, NoRandomness};
use crate::store::Store;
use crate::wrong_codes::{self, Line};

pub const MIN_PASSWORD_CHARS: usize = 10;
pub(crate) const MAX_PASSWORD_BYTES: usize = 1000;
/// A session ends this long after its last use, and in any case this long after signing in.
pub const SESSION_IDLE_MS: i64 = 24 * 60 * 60 * 1000;
pub const SESSION_LIFE_MS: i64 = 30 * SESSION_IDLE_MS;
/// So many sessions one person has at most; the one used longest ago gives way to a new one. Each is
/// a tab, and nobody works in so many. Without a limit, whoever signs in from a program that keeps no
/// cookie would let the table grow for a day and longer.
pub const MAX_SESSIONS: i64 = 64;
/// The last use is written down at most this often.
const TOUCH_MS: i64 = 60 * 1000;
/// What a password is compared with when there is none: as much work as a real one. Its costs are
/// those of [`Argon2::default`], see the test below.
const NOBODYS_HASH: &[u8] = b"$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("the setup code is wrong")]
    WrongCode,
    #[error("the password is wrong")]
    WrongPassword,
    #[error("the invite is wrong, used or expired")]
    Invite,
    #[error("the password must have at least {MIN_PASSWORD_CHARS} characters")]
    PasswordLength,
    #[error("this password is one of the first anybody would try")]
    PasswordCommon,
    /// Never why: whoever asks may be somebody who tries.
    #[error("this passkey does not sign in here")]
    Passkey,
    #[error("this server is already set up")]
    AlreadySetUp,
    #[error("this server is not set up yet")]
    NotSetUp,
    #[error("not signed in")]
    SignedOut,
    #[error(transparent)]
    Factor(#[from] FactorError),
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error("hashing the password: {0}")]
    Hash(HashError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
    #[error("the server is stopping")]
    Stopping,
}

/// What opens a new session. Neither of the two is enough alone, see [`Admin::session_of_page`].
pub struct SignedIn {
    /// Goes into the cookie, which the browser sends to every port of the host.
    pub token: Zeroizing<String>,
    /// Goes to the page alone, which sends it in a header.
    pub secret: Zeroizing<String>,
}

/// Somebody who is signed in, in one tab. Only [`Admin`] makes one.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    /// The hash of the tab's secret, which names the session.
    id: [u8; 32],
    /// The hash of the token that all tabs of the browser share.
    token_hash: [u8; 32],
    person: Person,
}

impl Session {
    #[cfg(test)]
    pub(crate) fn invented(id: u8) -> Self {
        Self {
            id: [id; 32],
            token_hash: [0; 32],
            person: Person::Admin,
        }
    }

    /// What names it, for what is kept for it alone.
    pub(crate) fn id(self) -> [u8; 32] {
        self.id
    }

    pub(crate) fn is_same(self, other: Self) -> bool {
        self.id == other.id
    }

    /// Whether one of these is the token of its cookie.
    fn has_token(self, tokens: &[&str]) -> bool {
        tokens
            .iter()
            .any(|token| secret::is_same(&secret::hash(token), &self.token_hash))
    }

    pub fn person(self) -> Person {
        self.person
    }

    /// `None` for a member.
    pub fn of_admin(self) -> Option<AdminSession> {
        (self.person == Person::Admin).then_some(AdminSession(self))
    }
}

/// Proof that the admin is signed in, for what is closed to members.
#[derive(Debug, Clone, Copy)]
pub struct AdminSession(Session);

impl AdminSession {
    pub fn session(self) -> Session {
        self.0
    }
}

/// Whoever an attempt to sign in is about, with the password they have now.
pub struct Claim {
    who: Option<Person>,
    password_hash: Option<Vec<u8>>,
    line: LineKey,
    /// See [`Admin::known_browser`].
    from_known: bool,
    /// See [`Claim::beside`].
    tokens: Vec<Zeroizing<String>>,
}

/// The hash of what somebody calls themselves, so that a long name takes no memory. Of the name and
/// not of the person: how long an answer takes must not tell whether somebody has the name.
type LineKey = [u8; 32];

impl Claim {
    /// `None` when nobody has the name.
    pub fn who(&self) -> Option<Person> {
        self.who
    }

    /// The tokens in the cookies the browser has already. A new tab of somebody who is signed in
    /// takes over theirs: the browser keeps one cookie, and another token in it would sign their
    /// other tabs out.
    pub fn beside(&mut self, tokens: &[&str]) {
        self.tokens = tokens
            .iter()
            .map(|token| Zeroizing::new((*token).to_owned()))
            .collect();
    }
}

pub struct Admin {
    pool: SqlitePool,
    /// Only while there is no password. New at every start, shown in the server's log.
    setup_code: Mutex<Option<Zeroizing<String>>>,
    /// Argon2 takes 19 MiB and a whole processor; one at a time is enough for one admin.
    hashing: Arc<Semaphore>,
    /// Whoever waits for a check of the same name's password does it here first. With a single line
    /// for all, one member with many sign-ins at once would hold up everybody else.
    lines: Mutex<HashMap<LineKey, Weak<Semaphore>>>,
    browsers: KnownBrowsers,
    factors: SecondFactors,
}

impl Admin {
    pub async fn open(store: &Store) -> Result<Self, AdminError> {
        let admin = Self {
            pool: store.pool(),
            setup_code: Mutex::default(),
            hashing: Arc::new(Semaphore::new(1)),
            lines: Mutex::default(),
            browsers: KnownBrowsers::of(store),
            factors: SecondFactors::of(store),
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

    /// The one an attempt to sign in names: nobody or `admin` is the admin.
    pub async fn claim(&self, name: Option<&str>) -> Result<Claim, AdminError> {
        let key = name.map(name_key).unwrap_or_default();
        if key.is_empty() || key == ADMIN_NAME {
            return self.claim_of(Person::Admin).await;
        }
        let line = secret::hash(&key);
        let row: Option<(i64, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT id, IIF(locked = 0, password, NULL) FROM members WHERE name_key = ?",
        )
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        let (id, password_hash) = row.unzip();
        Ok(Claim {
            who: id.map(Person::Member),
            password_hash: password_hash.flatten(),
            line,
            from_known: false,
            tokens: Vec::new(),
        })
    }

    /// For somebody who is signed in and shows the password again.
    pub async fn claim_of(&self, who: Person) -> Result<Claim, AdminError> {
        let query = match who {
            Person::Admin => sqlx::query_scalar(
                "SELECT value FROM meta WHERE key = 'admin_password' AND ?1 IS NULL",
            ),
            Person::Member(_) => sqlx::query_scalar(
                "SELECT password FROM members
                 WHERE id = ?1 AND locked = 0 AND password IS NOT NULL",
            ),
        };
        Ok(Claim {
            who: Some(who),
            password_hash: query
                .bind(who.member_id())
                .fetch_optional(&self.pool)
                .await?,
            line: secret::hash(&format!("{who:?}")),
            from_known: false,
            tokens: Vec::new(),
        })
    }

    pub async fn is_set_up(&self) -> Result<bool, AdminError> {
        Ok(self.claim_of(Person::Admin).await?.password_hash.is_some())
    }

    /// Sets the first password and signs in. The code proves access to the server itself, so
    /// nobody on the network can claim a fresh one.
    pub async fn set_up(
        &self,
        code: &str,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<SignedIn, AdminError> {
        let Some(expected) = self.setup_code() else {
            return Err(AdminError::AlreadySetUp);
        };
        let matches =
            secret::hash(&secret::normalized(code)) == secret::hash(&secret::normalized(&expected));
        if !matches {
            return Err(AdminError::WrongCode);
        }
        check_new(&password, None)?;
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
        self.sign_in(Person::Admin, &hash, false, &[], now_ms).await
    }

    /// Sets the password of the member the code was made for, once, and signs them in.
    pub async fn join(
        &self,
        code: &str,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<(SignedIn, Person), AdminError> {
        check_length(&password)?;
        let code_hash = secret::hash(code.trim());
        // Asked first, so a wrong code costs no hashing.
        let name: Option<String> = sqlx::query_scalar(
            "SELECT name FROM members
             WHERE invite_hash = ? AND invite_expires_ms > ? AND locked = 0",
        )
        .bind(code_hash.as_slice())
        .bind(now_ms)
        .fetch_optional(&self.pool)
        .await?;
        check_new(&password, Some(&name.ok_or(AdminError::Invite)?))?;
        let hash = self.hash(password).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let id: Option<i64> = sqlx::query_scalar(
            "UPDATE members SET password = ?, invite_hash = NULL, invite_expires_ms = NULL
             WHERE invite_hash = ? AND invite_expires_ms > ? AND locked = 0 RETURNING id",
        )
        .bind(&hash)
        .bind(code_hash.as_slice())
        .bind(now_ms)
        .fetch_optional(&mut *tx)
        .await?;
        let who = Person::Member(id.ok_or(AdminError::Invite)?);
        let signed_in = start_session(&mut tx, who, &hash, false, &[], now_ms).await?;
        tx.commit().await?;
        Ok((signed_in, who))
    }

    /// Without `code` this fails with [`FactorError::CodeNeeded`] once
    /// the password is right and the second factor is on.
    pub async fn log_in(
        &self,
        mut claim: Claim,
        password: Zeroizing<String>,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<SignedIn, AdminError> {
        let tokens = std::mem::take(&mut claim.tokens);
        let (who, hash, proven) = self.prove(claim, password, code, now_ms).await?;
        self.sign_in(who, &hash, proven, &tokens, now_ms).await
    }

    /// The password and, while the second factor is on, a code, which is used up. The answer is
    /// whose it is, the hash of the password and whether there was a code to ask for.
    async fn prove(
        &self,
        claim: Claim,
        password: Zeroizing<String>,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<(Person, Vec<u8>, bool), AdminError> {
        let known = claim.from_known;
        let (who, hash) = self.check_password(claim, password).await?;
        let proven = self
            .factors
            .check(Line { who, known }, code, now_ms)
            .await?;
        Ok((who, hash, proven))
    }

    /// Before what a session alone is not enough for. Whoever does it asks [`Confirmed::holds`] in
    /// its transaction.
    pub async fn confirm_again(
        &self,
        session: Session,
        claim: Claim,
        password: Zeroizing<String>,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<Confirmed, AdminError> {
        let (who, password_hash, proven) = self.prove(claim, password, code, now_ms).await?;
        Ok(Confirmed {
            who,
            session: session.id,
            password_hash,
            proven,
        })
    }

    /// For what is only shown and changes nothing.
    pub async fn require(&self, confirmed: &Confirmed) -> Result<(), AdminError> {
        let mut connection = self.pool.acquire().await?;
        require(confirmed, &mut connection).await
    }

    pub async fn second_factor(&self, who: Person) -> Result<SecondFactor, AdminError> {
        let left = self.factors.codes_left(who).await?;
        Ok(SecondFactor {
            enabled: left.is_some(),
            recovery_codes_left: left.unwrap_or(0),
        })
    }

    pub async fn begin_second_factor(
        &self,
        claim: Claim,
        password: Zeroizing<String>,
        now_ms: i64,
    ) -> Result<SecondFactorSecret, AdminError> {
        let (who, _) = self.check_password(claim, password).await?;
        let member = self.name(who).await?;
        let secret = self.factors.begin(who, now_ms).await?;
        Ok(SecondFactorSecret {
            uri: second_factor::uri(&secret, member.as_deref()),
            secret: secret.to_string(),
        })
    }

    /// `None` for the admin.
    async fn name(&self, who: Person) -> Result<Option<String>, AdminError> {
        Ok(sqlx::query_scalar("SELECT name FROM members WHERE id = ?")
            .bind(who.member_id())
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Notes each right password that no right code followed for some time.
    pub async fn note_abandoned(&self, now_ms: i64) -> Result<(), AdminError> {
        Ok(wrong_codes::note_abandoned(&self.pool, now_ms).await?)
    }

    /// The recovery codes, this one time.
    pub async fn confirm_second_factor(
        &self,
        session: Session,
        code: &str,
        now_ms: i64,
    ) -> Result<RecoveryCodes, AdminError> {
        let confirmed = self
            .factors
            .confirm(session.person, code, &session.id, now_ms);
        let codes = confirmed.await?;
        Ok(RecoveryCodes {
            codes: codes.iter().map(|code| code.to_string()).collect(),
        })
    }

    /// With the admin's every access of a boot stick ends too.
    pub async fn disable_second_factor(
        &self,
        session: Session,
        claim: Claim,
        password: Zeroizing<String>,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<(), AdminError> {
        let confirmed = self
            .confirm_again(session, claim, password, code, now_ms)
            .await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        require(&confirmed, &mut tx).await?;
        self.factors.remove(&mut tx, confirmed.who, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn sign_in(
        &self,
        who: Person,
        password_hash: &[u8],
        proven: bool,
        tokens: &[Zeroizing<String>],
        now_ms: i64,
    ) -> Result<SignedIn, AdminError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let signed_in = start_session(&mut tx, who, password_hash, proven, tokens, now_ms).await?;
        tx.commit().await?;
        Ok(signed_in)
    }

    /// The session of the page that sent this secret, from a browser with the session's token in
    /// one of its cookies. The secret is looked for by its hash, so the time that takes tells
    /// nothing about it, and the token is compared in constant time.
    pub async fn session_of_page(
        &self,
        tokens: &[&str],
        secret: &str,
        now_ms: i64,
    ) -> Result<Session, AdminError> {
        self.good(secret::hash(secret), tokens, now_ms).await
    }

    /// The session somebody has just opened.
    pub async fn session(&self, opened: &SignedIn, now_ms: i64) -> Result<Session, AdminError> {
        self.session_of_page(&[&opened.token], &opened.secret, now_ms)
            .await
    }

    /// The session a ticket was made for, from a browser with the session's token.
    pub async fn ticketed(
        &self,
        session: Session,
        tokens: &[&str],
        now_ms: i64,
    ) -> Result<Session, AdminError> {
        self.good(session.id, tokens, now_ms).await
    }

    async fn good(
        &self,
        id: [u8; 32],
        tokens: &[&str],
        now_ms: i64,
    ) -> Result<Session, AdminError> {
        let session = self.session_of(id, now_ms).await?;
        let session = session.has_token(tokens).then_some(session);
        session.ok_or(AdminError::SignedOut)
    }

    /// Whether a session is still good, for an answer that takes long.
    pub async fn still(&self, session: Session, now_ms: i64) -> Result<(), AdminError> {
        self.session_of(session.id, now_ms).await.map(drop)
    }

    async fn session_of(&self, id: [u8; 32], now_ms: i64) -> Result<Session, AdminError> {
        // Whoever locks a member or takes the password away ends the sessions as well; this holds
        // even if one was left.
        let row: Option<(Vec<u8>, i64, Option<i64>)> = sqlx::query_as(
            "SELECT token_hash, last_used_ms, member_id FROM sessions
             WHERE secret_hash = ? AND created_ms > ? AND last_used_ms > ?
               AND (member_id IS NULL OR member_id IN
                    (SELECT id FROM members WHERE locked = 0 AND password IS NOT NULL))",
        )
        .bind(id.as_slice())
        .bind(now_ms - SESSION_LIFE_MS)
        .bind(now_ms - SESSION_IDLE_MS)
        .fetch_optional(&self.pool)
        .await?;
        let (token_hash, last_used_ms, member) = row.ok_or(AdminError::SignedOut)?;
        // The table holds nothing of another length.
        let token_hash = token_hash.try_into().map_err(|_| AdminError::SignedOut)?;
        if now_ms - last_used_ms > TOUCH_MS {
            sqlx::query("UPDATE sessions SET last_used_ms = ? WHERE secret_hash = ?")
                .bind(now_ms)
                .bind(id.as_slice())
                .execute(&self.pool)
                .await?;
            if member.is_some() {
                sqlx::query("UPDATE members SET last_seen_ms = ? WHERE id = ?")
                    .bind(now_ms)
                    .bind(member)
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(Session {
            id,
            token_hash,
            person: Person::from_member_id(member),
        })
    }

    /// Ends the session of the page with this secret, and with it every tab that has its cookie.
    /// The secret alone is enough: the browser may have another cookie by now, and with the old one
    /// the session would open again. Says whether the cookie is one of `tokens`: any other belongs
    /// to somebody else's session and stays.
    pub async fn log_out(&self, tokens: &[&str], secret: &str) -> Result<bool, AdminError> {
        let ended: Vec<Vec<u8>> = sqlx::query_scalar(
            "DELETE FROM sessions
             WHERE token_hash = (SELECT token_hash FROM sessions WHERE secret_hash = ?)
             RETURNING token_hash",
        )
        .bind(secret::hash(secret).as_slice())
        .fetch_all(&self.pool)
        .await?;
        let token_hash = ended.first().ok_or(AdminError::SignedOut)?;
        Ok(tokens
            .iter()
            .any(|token| secret::hash(token).as_slice() == token_hash.as_slice()))
    }

    /// Ends every other session and every passkey of the same person, and with the admin's every open invite and every
    /// access of a boot stick: whoever knew the old password is out.
    pub async fn change_password(
        &self,
        session: Session,
        claim: Claim,
        old: Zeroizing<String>,
        new: Zeroizing<String>,
        code: Option<&str>,
        now_ms: i64,
    ) -> Result<(), AdminError> {
        // First: a password that is no good costs no code.
        check_new(&new, self.name(session.person).await?.as_deref())?;
        let confirmed = self
            .confirm_again(session, claim, old, code, now_ms)
            .await?;
        let who = confirmed.who;
        let new_hash = self.hash(new).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        require(&confirmed, &mut tx).await?;
        let change = match who {
            Person::Admin => sqlx::query(
                "UPDATE meta SET value = ?1
                 WHERE key = 'admin_password' AND value = ?2 AND ?3 IS NULL",
            ),
            Person::Member(_) => sqlx::query(
                "UPDATE members SET password = ?1 WHERE id = ?3 AND password = ?2 AND locked = 0",
            ),
        };
        let changed = change
            .bind(new_hash)
            .bind(confirmed.password_hash)
            .bind(who.member_id())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if changed == 0 {
            return Err(AdminError::WrongPassword);
        }
        self.factors
            .end_others(&mut tx, who, &session.id, now_ms)
            .await?;
        wrong_codes::forget(&mut tx, who).await?;
        passkeys::forget(&mut tx, who).await?;
        note(&mut tx, who, Deed::PasswordChanged, None, None, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    /// For whoever lost the password but has access to the server itself: back to the setup.
    /// The second factor, the passkeys, the open invites, the links to files and the accesses of boot sticks go as
    /// well. Members, devices and backups stay.
    pub async fn forget_password(&self) -> Result<(), AdminError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM meta WHERE key = 'admin_password'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE member_id IS NULL")
            .execute(&mut *tx)
            .await?;
        second_factor::remove(&mut tx, Person::Admin).await?;
        passkeys::forget(&mut tx, Person::Admin).await?;
        self.factors.end_invites(&mut tx, now_ms()).await?;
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

    /// The cookie for a browser that has just shown the right password of this person; `None` when
    /// there is no password any more.
    pub async fn browser_cookie(&self, who: Person) -> Result<Option<String>, AdminError> {
        match self.claim_of(who).await?.password_hash {
            Some(hash) => Ok(Some(self.browsers.issue(&hash)?)),
            None => Ok(None),
        }
    }

    /// The browser the first of these cookies names that was signed for the password this person has
    /// now. Another site can set a cookie of the same name that comes first; it must not hide the
    /// real one. A cookie one person got never counts for another. The claim remembers whether there was
    /// one: wrong codes from there are counted apart.
    pub fn known_browser(&self, claim: &mut Claim, cookies: &[&str]) -> Option<BrowserId> {
        let hash = claim.password_hash.as_ref()?;
        let known = cookies
            .iter()
            .find_map(|cookie| self.browsers.check(cookie, hash));
        claim.from_known = known.is_some();
        known
    }

    /// Whose password it is, and the stored hash it fits. Without a password there is still one to
    /// compare with, so the time does not tell why it is wrong.
    async fn check_password(
        &self,
        claim: Claim,
        password: Zeroizing<String>,
    ) -> Result<(Person, Vec<u8>), AdminError> {
        let Claim {
            who,
            password_hash,
            line,
            ..
        } = claim;
        if who == Some(Person::Admin) && password_hash.is_none() {
            return Err(AdminError::NotSetUp);
        }
        if password.len() > MAX_PASSWORD_BYTES {
            return Err(AdminError::WrongPassword);
        }
        let real = who.filter(|_| password_hash.is_some());
        let stored = password_hash.unwrap_or_else(|| NOBODYS_HASH.to_vec());
        let line = self.line(line);
        let _next = line.acquire().await.map_err(|_| AdminError::Stopping)?;
        let fits = self.hashing_work(move || {
            let text =
                str::from_utf8(&stored).map_err(|_| AdminError::Hash(HashError::Internal))?;
            let hash = PasswordHash::new(text).map_err(|error| AdminError::Hash(error.into()))?;
            match Argon2::default().verify_password(password.as_bytes(), &hash) {
                Ok(()) => Ok(stored),
                Err(HashError::PasswordInvalid) => Err(AdminError::WrongPassword),
                Err(error) => Err(AdminError::Hash(error)),
            }
        });
        let stored = fits.await?;
        Ok((real.ok_or(AdminError::WrongPassword)?, stored))
    }

    fn line(&self, key: LineKey) -> Arc<Semaphore> {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.retain(|_, line| line.strong_count() > 0);
        if let Some(line) = lines.get(&key).and_then(Weak::upgrade) {
            return line;
        }
        let line = Arc::new(Semaphore::new(1));
        lines.insert(key, Arc::downgrade(&line));
        line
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

/// `name`: of a member.
fn check_new(password: &str, name: Option<&str>) -> Result<(), AdminError> {
    check_length(password)?;
    match is_common(password, name) {
        true => Err(AdminError::PasswordCommon),
        false => Ok(()),
    }
}

async fn require(
    confirmed: &Confirmed,
    connection: &mut SqliteConnection,
) -> Result<(), AdminError> {
    let holds = confirmed.holds(connection).await?;
    holds.then_some(()).ok_or(AdminError::WrongPassword)
}

/// Starts a session, unless the password changed since `password_hash` was read, the member was
/// locked or the second factor was turned on without having been asked for. One transaction, so
/// whoever takes the right to sign in away finds every session there is.
///
/// `tokens`: see [`Claim::beside`]. One of them is taken only while it is in a session of the same
/// person; whoever else knows it can do nothing with it.
pub(crate) async fn start_session(
    tx: &mut SqliteConnection,
    who: Person,
    password_hash: &[u8],
    proven: bool,
    tokens: &[Zeroizing<String>],
    now_ms: i64,
) -> Result<SignedIn, AdminError> {
    sqlx::query("DELETE FROM sessions WHERE created_ms <= ? OR last_used_ms <= ?")
        .bind(now_ms - SESSION_LIFE_MS)
        .bind(now_ms - SESSION_IDLE_MS)
        .execute(&mut *tx)
        .await?;
    let mut own = None;
    for token in tokens {
        let is_own: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = ? AND member_id IS ?)",
        )
        .bind(secret::hash(token).as_slice())
        .bind(who.member_id())
        .fetch_one(&mut *tx)
        .await?;
        if is_own {
            own = Some(token.clone());
            break;
        }
    }
    let signed_in = SignedIn {
        token: match own {
            Some(token) => token,
            None => secret::token()?,
        },
        secret: secret::token()?,
    };
    let insert = match who {
        Person::Admin => sqlx::query(
            "INSERT INTO sessions (secret_hash, token_hash, created_ms, last_used_ms, member_id)
             SELECT ?1, ?6, ?2, ?2, ?5 FROM meta WHERE key = 'admin_password' AND value = ?3
               AND (?4 OR NOT EXISTS (SELECT 1 FROM second_factors WHERE member_id IS NULL))",
        ),
        Person::Member(_) => sqlx::query(
            "INSERT INTO sessions (secret_hash, token_hash, created_ms, last_used_ms, member_id)
             SELECT ?1, ?6, ?2, ?2, id FROM members WHERE id = ?5 AND password = ?3 AND locked = 0
               AND (?4 OR NOT EXISTS (SELECT 1 FROM second_factors WHERE member_id = ?5))",
        ),
    };
    let inserted = insert
        .bind(secret::hash(&signed_in.secret).as_slice())
        .bind(now_ms)
        .bind(password_hash)
        .bind(proven)
        .bind(who.member_id())
        .bind(secret::hash(&signed_in.token).as_slice())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if inserted == 0 {
        return Err(AdminError::WrongPassword);
    }
    // The new one is left out by its name: with a clock that went back it is not the last used.
    sqlx::query(
        "DELETE FROM sessions WHERE secret_hash IN
         (SELECT secret_hash FROM sessions WHERE member_id IS ?1 AND secret_hash <> ?2
          ORDER BY last_used_ms DESC, created_ms DESC LIMIT -1 OFFSET ?3)",
    )
    .bind(who.member_id())
    .bind(secret::hash(&signed_in.secret).as_slice())
    .bind(MAX_SESSIONS - 1)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE members SET last_seen_ms = ? WHERE id = ?")
        .bind(now_ms)
        .bind(who.member_id())
        .execute(&mut *tx)
        .await?;
    note(tx, who, Deed::SignedIn, None, None, now_ms).await?;
    Ok(signed_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Else a wrong name could be told from a wrong password by the time of the answer.
    #[test]
    fn nobodys_hash_costs_as_much_as_a_real_one() {
        let real: PasswordHash = Argon2::default().hash_password(b"a password").unwrap();
        let nobodys = PasswordHash::new(str::from_utf8(NOBODYS_HASH).unwrap()).unwrap();
        assert_eq!(nobodys.algorithm, real.algorithm);
        assert_eq!(nobodys.version, real.version);
        assert_eq!(nobodys.params, real.params);
        let length = |hash: &PasswordHash| (hash.salt.unwrap().len(), hash.hash.unwrap().len());
        assert_eq!(length(&nobodys), length(&real));
        assert!(matches!(
            Argon2::default().verify_password(b"a password", &nobodys),
            Err(HashError::PasswordInvalid)
        ));
    }
}
