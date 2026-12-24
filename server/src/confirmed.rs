//! What somebody showed again before they do what a session alone is not enough for.

use sqlx::SqliteConnection;

use crate::person::Person;

/// The password and, while the second factor is on, a code were right a moment ago. Only
/// [`crate::admin::Admin`] makes one. Without `Debug`, for the hash.
pub struct Confirmed {
    pub(crate) who: Person,
    /// The hash of the token of the session it was asked for in.
    pub(crate) session: [u8; 32],
    pub(crate) password_hash: Vec<u8>,
    /// Whether there was a code to ask for.
    pub(crate) proven: bool,
}

/// What stands behind a request for something that takes protection away.
#[derive(Clone, Copy)]
pub enum Asked<'a> {
    /// The server itself, which answers for it. Never a request.
    Trusted,
    /// A session alone.
    Session,
    Confirmed(&'a Confirmed),
}

impl Asked<'_> {
    /// Asked in the transaction that does it, see [`Confirmed`].
    pub(crate) async fn is_enough(
        self,
        connection: &mut SqliteConnection,
    ) -> Result<bool, sqlx::Error> {
        match self {
            Self::Trusted => Ok(true),
            Self::Session => Ok(false),
            Self::Confirmed(confirmed) => confirmed.holds(connection).await,
        }
    }
}

impl Confirmed {
    /// Whether it still counts. Asked in the transaction that does what was confirmed: checking a
    /// password takes long, and in the meantime somebody may have changed it, turned the second
    /// factor on or ended the session, all of which are meant to keep out whoever asks here.
    pub(crate) async fn holds(
        &self,
        connection: &mut SqliteConnection,
    ) -> Result<bool, sqlx::Error> {
        let query = match self.who {
            Person::Admin => sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = ?1 AND member_id IS ?4)
                   AND EXISTS (SELECT 1 FROM meta WHERE key = 'admin_password' AND value = ?2)
                   AND (?3 OR NOT EXISTS (SELECT 1 FROM second_factors WHERE member_id IS ?4))",
            ),
            Person::Member(_) => sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = ?1 AND member_id IS ?4)
                   AND EXISTS (SELECT 1 FROM members WHERE id = ?4 AND password = ?2 AND locked = 0)
                   AND (?3 OR NOT EXISTS (SELECT 1 FROM second_factors WHERE member_id IS ?4))",
            ),
        };
        query
            .bind(self.session.as_slice())
            .bind(&self.password_hash)
            .bind(self.proven)
            .bind(self.who.member_id())
            .fetch_one(connection)
            .await
    }
}
