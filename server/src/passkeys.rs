//! Signing in with a passkey, by the admin and by members, each with their own. It stands for the
//! password and the code, because the authenticator checked the person itself. Nothing else asks for
//! one: where the password is asked for again, it stays the password.
//!
//! A challenge for signing in is not kept: anybody may ask for one, and a list of them could be
//! filled. It carries its time and a check value instead, under a key that lives as long as the
//! process. Only those that were shown are remembered, so that none counts twice, and those come through
//! the limit for guessing.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hangar_backup_protocol::passkey::{
    NewPasskey, Passkey, PasskeyChallenge, PasskeyCreation, PasskeyLogin, Passkeys as Listed,
    MAX_PASSKEYS, MAX_PASSKEY_NAME_CHARS, PASSKEY_SECONDS,
};
use hangar_backup_protocol::people::{Deed, ADMIN_NAME};
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use sqlx::{SqliteConnection, SqlitePool};
use zeroize::Zeroizing;

use crate::activity::{note, note_each};
use crate::admin::{start_session, AdminError, Session, SignedIn};
use crate::confirmed::Confirmed;
use crate::person::Person;
use crate::secret::NoRandomness;
use crate::store::Store;
use crate::webauthn::{self, Algorithm, Client, Kept, Purpose, Refused, Site};

const LIFE_MS: i64 = PASSKEY_SECONDS * 1000;
const RANDOM_BYTES: usize = 32;
const TIME_BYTES: usize = 8;
const MAC_BYTES: usize = 32;
const LOGIN_BYTES: usize = RANDOM_BYTES + TIME_BYTES + MAC_BYTES;
const MOST: i64 = MAX_PASSKEYS as i64;

#[derive(Debug, thiserror::Error)]
pub enum PasskeyError {
    #[error("passkeys need an https:// address with a name; set HANGAR_BACKUP_PUBLIC_URL to it")]
    NoHost,
    #[error("the name must have 1 to {MAX_PASSKEY_NAME_CHARS} characters that can be seen")]
    Name,
    #[error("there are {MAX_PASSKEYS} passkeys already")]
    TooMany,
    #[error("begin again: it took too long or was not begun")]
    NotBegun,
    #[error("there is no such passkey")]
    Unknown,
    #[error(transparent)]
    Random(#[from] NoRandomness),
    #[error(transparent)]
    Admin(#[from] AdminError),
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<Refused> for AdminError {
    fn from(_: Refused) -> Self {
        Self::Passkey
    }
}

impl From<Refused> for PasskeyError {
    fn from(refused: Refused) -> Self {
        Self::Admin(refused.into())
    }
}

/// A passkey that is about to be made.
struct Begun {
    challenge: [u8; RANDOM_BYTES],
    confirmed: Confirmed,
    at_ms: i64,
}

/// The one a sign-in names.
#[derive(sqlx::FromRow)]
pub struct Known {
    id: i64,
    member_id: Option<i64>,
    public_key: Vec<u8>,
    algorithm: i32,
    backup_eligible: bool,
}

impl Known {
    pub fn who(&self) -> Person {
        Person::from_member_id(self.member_id)
    }
}

pub struct Passkeys {
    pool: SqlitePool,
    site: Option<Site>,
    /// For the names the authenticators keep of the people here.
    handles: Zeroizing<[u8; 32]>,
    /// For the challenges, new at every start.
    challenges: Zeroizing<[u8; 32]>,
    /// The random part of those that were shown, and when each was made.
    shown: Mutex<HashMap<[u8; RANDOM_BYTES], i64>>,
    /// By session: one at a time.
    begun: Mutex<HashMap<[u8; 32], Begun>>,
}

impl Passkeys {
    /// `address`: only the one that was set. Whoever asks could write any into a header.
    pub fn new(store: &Store, address: Option<&str>) -> Result<Self, NoRandomness> {
        let mut challenges = Zeroizing::new([0; 32]);
        getrandom::fill(challenges.as_mut()).map_err(|_| NoRandomness)?;
        Ok(Self {
            pool: store.pool(),
            site: address.and_then(Site::of),
            handles: store.mac_key("passkeys"),
            challenges,
            shown: Mutex::default(),
            begun: Mutex::default(),
        })
    }

    fn site(&self) -> Result<&Site, PasskeyError> {
        self.site.as_ref().ok_or(PasskeyError::NoHost)
    }

    pub async fn list(&self, who: Person) -> Result<Listed, PasskeyError> {
        let rows: Vec<(i64, String, i64, Option<i64>)> = sqlx::query_as(
            "SELECT id, name, created_ms, last_used_ms FROM passkeys
             WHERE member_id IS ? ORDER BY id",
        )
        .bind(who.member_id())
        .fetch_all(&self.pool)
        .await?;
        let keys = rows.into_iter().map(|(id, name, created, used)| Passkey {
            id,
            name,
            created_at: created.div_euclid(1000),
            last_used_at: used.map(|used| used.div_euclid(1000)),
        });
        Ok(Listed {
            host: self.site.as_ref().map(|site| site.host.clone()),
            keys: keys.collect(),
        })
    }

    /// Without an address that has a name nobody needs to show their password for one.
    pub fn is_possible(&self) -> Result<(), PasskeyError> {
        self.site().map(drop)
    }

    pub async fn begin(
        &self,
        confirmed: Confirmed,
        now_ms: i64,
    ) -> Result<PasskeyCreation, PasskeyError> {
        let site = self.site()?;
        let who = confirmed.who;
        let there: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT credential FROM passkeys WHERE member_id IS ? ORDER BY id")
                .bind(who.member_id())
                .fetch_all(&self.pool)
                .await?;
        if there.len() >= MAX_PASSKEYS {
            return Err(PasskeyError::TooMany);
        }
        let name: Option<String> = sqlx::query_scalar("SELECT name FROM members WHERE id = ?")
            .bind(who.member_id())
            .fetch_optional(&self.pool)
            .await?;
        let challenge = random()?;
        let mut begun = locked(&self.begun);
        begun.retain(|_, one| is_open(one.at_ms, now_ms));
        begun.insert(
            confirmed.session,
            Begun {
                challenge,
                confirmed,
                at_ms: now_ms,
            },
        );
        Ok(PasskeyCreation {
            challenge: webauthn::encode(&challenge),
            host: site.host.clone(),
            user_handle: webauthn::encode(&self.handle(who)),
            user_name: name.unwrap_or_else(|| ADMIN_NAME.to_owned()),
            exclude: there.iter().map(|one| webauthn::encode(one)).collect(),
        })
    }

    /// The same for a person at any time, so an authenticator replaces its passkey instead of keeping
    /// two, and without a hint at who it is.
    fn handle(&self, who: Person) -> [u8; 32] {
        let id = who.member_id().unwrap_or(0);
        mac(&self.handles, &[&id.to_be_bytes()])
    }

    /// The challenge counts once, whatever comes of it.
    pub async fn save(
        &self,
        session: Session,
        new: &NewPasskey,
        now_ms: i64,
    ) -> Result<Passkey, PasskeyError> {
        let site = self.site()?;
        let name = new.name.trim();
        let long = (1..=MAX_PASSKEY_NAME_CHARS).contains(&name.chars().count());
        if !long || name.chars().any(char::is_control) {
            return Err(PasskeyError::Name);
        }
        let begun = locked(&self.begun).remove(&session.id());
        let begun = begun
            .filter(|begun| is_open(begun.at_ms, now_ms))
            .ok_or(PasskeyError::NotBegun)?;
        let client = Client::read(&new.client_data, Purpose::Create, site)?;
        if client.challenge != begun.challenge {
            return Err(Refused::Challenge.into());
        }
        let credential = webauthn::credential(&new.credential)?;
        let made = webauthn::check_new(
            &new.authenticator_data,
            &new.public_key,
            new.algorithm,
            &credential,
            site,
        )?;
        let who = begun.confirmed.who;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if !begun.confirmed.holds(&mut tx).await? {
            return Err(AdminError::WrongPassword.into());
        }
        let there: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM passkeys WHERE member_id IS ?")
            .bind(who.member_id())
            .fetch_one(&mut *tx)
            .await?;
        if there >= MOST {
            return Err(PasskeyError::TooMany);
        }
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO passkeys
               (member_id, credential, public_key, algorithm, counter, backup_eligible, name,
                created_ms)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(who.member_id())
        .bind(credential)
        .bind(made.public_key)
        .bind(new.algorithm)
        .bind(made.counter)
        .bind(made.backup_eligible)
        .bind(name)
        .bind(now_ms)
        .fetch_optional(&mut *tx)
        .await?;
        // Somebody has one of this name already.
        let id = id.ok_or(Refused::Credential)?;
        note_each(&mut tx, who, Deed::PasskeyAdded, MOST, now_ms).await?;
        tx.commit().await?;
        Ok(Passkey {
            id,
            name: name.to_owned(),
            created_at: now_ms.div_euclid(1000),
            last_used_at: None,
        })
    }

    /// Sessions that were opened with it go on; a new password ends those as well.
    pub async fn remove(&self, who: Person, id: i64, now_ms: i64) -> Result<(), PasskeyError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let gone = sqlx::query("DELETE FROM passkeys WHERE id = ? AND member_id IS ?")
            .bind(id)
            .bind(who.member_id())
            .execute(&mut *tx)
            .await?;
        if gone.rows_affected() == 0 {
            return Err(PasskeyError::Unknown);
        }
        note(&mut tx, who, Deed::PasskeyRemoved, None, None, now_ms).await?;
        tx.commit().await?;
        Ok(())
    }

    pub fn challenge(&self, now_ms: i64) -> Result<PasskeyChallenge, PasskeyError> {
        let site = self.site()?;
        let random = random()?;
        let time = now_ms.to_be_bytes();
        let mac = mac(&self.challenges, &[&random, &time]);
        Ok(PasskeyChallenge {
            challenge: webauthn::encode(&[random.as_slice(), &time, &mac].concat()),
            host: site.host.clone(),
        })
    }

    /// Whether the server made it, not long ago, and nobody showed it before.
    fn take_challenge(&self, challenge: &[u8], now_ms: i64) -> Result<(), Refused> {
        let whole: &[u8; LOGIN_BYTES] = challenge.try_into().map_err(|_| Refused::Challenge)?;
        let (random, rest) = whole
            .split_first_chunk::<RANDOM_BYTES>()
            .ok_or(Refused::Challenge)?;
        let (time, shown_mac) = rest
            .split_first_chunk::<TIME_BYTES>()
            .ok_or(Refused::Challenge)?;
        let made_ms = i64::from_be_bytes(*time);
        let own = mac(&self.challenges, &[random, time]);
        aws_lc_rs::constant_time::verify_slices_are_equal(&own, shown_mac)
            .map_err(|_| Refused::Challenge)?;
        if !is_open(made_ms, now_ms) {
            return Err(Refused::Challenge);
        }
        let mut shown = locked(&self.shown);
        shown.retain(|_, made_ms| is_open(*made_ms, now_ms));
        match shown.insert(*random, made_ms) {
            None => Ok(()),
            Some(_) => Err(Refused::Challenge),
        }
    }

    /// The passkey a sign-in names, before anything of it is checked. That there is one says nothing to
    /// whoever asks: the answer is the same, and nobody guesses such an identifier.
    pub async fn known(&self, login: &PasskeyLogin) -> Result<Option<Known>, PasskeyError> {
        self.site()?;
        let Ok(credential) = webauthn::credential(&login.credential) else {
            return Ok(None);
        };
        let known = sqlx::query_as(
            "SELECT id, member_id, public_key, algorithm, backup_eligible FROM passkeys WHERE credential = ?",
        )
        .bind(credential)
        .fetch_optional(&self.pool)
        .await?;
        Ok(known)
    }

    /// Every reason against it is [`AdminError::Passkey`]. `tokens`: see [`start_session`].
    pub async fn log_in(
        &self,
        login: &PasskeyLogin,
        known: Option<Known>,
        tokens: &[Zeroizing<String>],
        now_ms: i64,
    ) -> Result<(SignedIn, Person), AdminError> {
        let site = self.site.as_ref().ok_or(AdminError::Passkey)?;
        let client = Client::read(&login.client_data, Purpose::SignIn, site)?;
        self.take_challenge(&client.challenge, now_ms)?;
        let known = known.ok_or(AdminError::Passkey)?;
        let counter = webauthn::check_use(
            &client,
            &login.authenticator_data,
            &login.signature,
            &Kept {
                public_key: &known.public_key,
                algorithm: Algorithm::of(known.algorithm).ok_or(AdminError::Passkey)?,
                backup_eligible: known.backup_eligible,
            },
            site,
        )?;
        let who = known.who();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        // One that does not count more than before may be a copy of the authenticator. In the same step
        // it is found again: it may have been removed meanwhile.
        let used = sqlx::query(
            "UPDATE passkeys SET counter = ?2, last_used_ms = ?3
             WHERE id = ?1 AND public_key = ?4 AND (counter < ?2 OR (counter = 0 AND ?2 = 0))",
        )
        .bind(known.id)
        .bind(counter)
        .bind(now_ms)
        .bind(&known.public_key)
        .execute(&mut *tx)
        .await?;
        if used.rows_affected() == 0 {
            return Err(AdminError::Passkey);
        }
        let password: Option<Vec<u8>> = match who {
            Person::Admin => {
                let query = "SELECT value FROM meta WHERE key = 'admin_password'";
                sqlx::query_scalar(query).fetch_optional(&mut *tx).await?
            }
            Person::Member(id) => {
                sqlx::query_scalar(
                    "SELECT password FROM members
                     WHERE id = ? AND locked = 0 AND password IS NOT NULL",
                )
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
            }
        };
        let password = password.ok_or(AdminError::Passkey)?;
        let signed_in = start_session(&mut tx, who, &password, true, tokens, now_ms).await;
        let signed_in = signed_in.map_err(|error| match error {
            AdminError::WrongPassword => AdminError::Passkey,
            other => other,
        })?;
        tx.commit().await?;
        Ok((signed_in, who))
    }
}

/// All of a person: with a new password, or without any.
pub async fn forget(connection: &mut SqliteConnection, who: Person) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM passkeys WHERE member_id IS ?")
        .bind(who.member_id())
        .execute(connection)
        .await?;
    Ok(())
}

/// Also over after the clock was set back.
fn is_open(made_ms: i64, now_ms: i64) -> bool {
    now_ms
        .checked_sub(made_ms)
        .is_some_and(|age| (0..LIFE_MS).contains(&age))
}

fn random() -> Result<[u8; RANDOM_BYTES], NoRandomness> {
    let mut bytes = [0; RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| NoRandomness)?;
    Ok(bytes)
}

fn mac(key: &[u8; 32], parts: &[&[u8]]) -> [u8; MAC_BYTES] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

fn locked<T>(map: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every change is a single step, so a panic leaves nothing half done.
    map.lock().unwrap_or_else(PoisonError::into_inner)
}
