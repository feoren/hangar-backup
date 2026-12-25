//! Signing in with a passkey (WebAuthn) instead of password and code, below `/api/v1`. All bytes are
//! base64url without padding. The browser hands over the public key and the authenticator data by
//! themselves, so nothing has to read CBOR.

use serde::{Deserialize, Serialize};

/// Of one person.
pub const MAX_PASSKEYS: usize = 10;
pub const MAX_PASSKEY_NAME_CHARS: usize = 40;
/// How long a challenge can be answered, once.
pub const PASSKEY_SECONDS: i64 = 5 * 60;

/// `GET /passkeys`: those of whoever asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passkeys {
    /// The name the passkeys are for, the host of the server's address. `None` when it has none that a
    /// browser takes: passkeys work only with a name, never with an IP address.
    pub host: Option<String>,
    pub keys: Vec<Passkey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passkey {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

/// Answer to `POST /passkeys/begin`, which takes the password and the code (`LoginRequest`).
#[derive(Clone, Serialize, Deserialize)]
pub struct PasskeyCreation {
    pub challenge: String,
    pub host: String,
    /// Says nothing about the person.
    pub user_handle: String,
    pub user_name: String,
    /// The credentials there are, so that a device does not make a second one.
    pub exclude: Vec<String>,
}

/// `POST /passkeys`, answer [`Passkey`].
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPasskey {
    pub name: String,
    pub credential: String,
    pub client_data: String,
    pub authenticator_data: String,
    /// `getPublicKey()`: SubjectPublicKeyInfo in DER.
    pub public_key: String,
    /// `getPublicKeyAlgorithm()`: -7, -8 or -257.
    pub algorithm: i32,
}

/// Answer to `POST /passkeys/challenge`, without a session. The same for everybody: it does not say
/// whether anybody has a passkey.
#[derive(Clone, Serialize, Deserialize)]
pub struct PasskeyChallenge {
    pub challenge: String,
    pub host: String,
}

/// `POST /passkeys/login`, answer `SignedIn`. It stands for password and code, because the
/// authenticator has to have checked the person itself.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasskeyLogin {
    pub credential: String,
    pub client_data: String,
    pub authenticator_data: String,
    pub signature: String,
}
