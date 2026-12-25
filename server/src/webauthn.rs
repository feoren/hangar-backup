//! What a browser hands over about a passkey, checked as WebAuthn Level 3 asks (7.1 and 7.2). Pure:
//! which challenges are open and whose key it is, [`crate::passkeys`] knows.
//!
//! No attestation: which make of authenticator it is does not matter here, so nothing reads CBOR. The
//! browser hands the public key over by itself.

use aws_lc_rs::signature::{
    ParsedPublicKey, VerificationAlgorithm, ECDSA_P256_SHA256_ASN1, ED25519,
    RSA_PKCS1_2048_8192_SHA256,
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::de::IgnoredAny;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

/// Longer ones no browser makes; the largest is a name in `origin`.
const MAX_CLIENT_DATA: usize = 4096;
/// Up to the identifier, whose length the protocol limits to 1023 bytes, a key and extensions.
const MAX_AUTHENTICATOR_DATA: usize = 4096;
pub const MAX_CREDENTIAL: usize = 1023;
/// SHA-256 of the host, the flags and the counter.
const HEAD_BYTES: usize = 32 + 1 + 4;
const AAGUID_BYTES: usize = 16;

const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const BACKUP_ELIGIBLE: u8 = 0x08;
const BACKED_UP: u8 = 0x10;
const ATTESTED: u8 = 0x40;
const EXTENSIONS: u8 = 0x80;

/// SubjectPublicKeyInfo of a key on P-256, up to the point itself, which is not compressed.
const P256_HEAD: &[u8] = &[
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const P256_POINT_BYTES: usize = 65;
/// The same for Ed25519.
const ED25519_HEAD: &[u8] = &[
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const ED25519_KEY_BYTES: usize = 32;
/// The same for RSA, up to the lengths: whatever else calls itself a key is none.
const RSA_IDENTIFIER: &[u8] = &[
    0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
];
/// Of 4096 bits with an exponent of up to eight bytes: a longer key only costs time at every sign-in.
const MAX_RSA_BYTES: usize = 560;
const MAX_SIGNATURE: usize = 512;

/// Why it does not count. For the tests: whoever asks only hears that it did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Encoding,
    ClientData,
    /// Made for the other of the two purposes.
    Purpose,
    Challenge,
    Origin,
    /// Another page had this one inside it.
    CrossOrigin,
    AuthenticatorData,
    Host,
    NotPresent,
    NotVerified,
    Credential,
    Key,
    Signature,
}

/// What a passkey is made for or used for; stands in what is signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Create,
    SignIn,
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Self::Create => "webauthn.create",
            Self::SignIn => "webauthn.get",
        }
    }
}

/// The server as browsers know it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub host: String,
    origin: String,
    host_hash: [u8; 32],
}

impl Site {
    /// `None` for an address no browser makes passkeys for: an IP address, or one without TLS on another
    /// computer.
    pub fn of(address: &str) -> Option<Self> {
        let address = address.to_ascii_lowercase();
        let (scheme, rest) = address.split_once("://")?;
        let (host, port) = match rest.split_once(':') {
            Some((host, port)) => (host, Some(port.parse::<u16>().ok()?)),
            None => (rest, None),
        };
        let usual = match scheme {
            "https" => 443,
            "http" if host == "localhost" => 80,
            _ => return None,
        };
        let is_label = |label: &str| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        // Browsers read a name that ends in a number as an IP address, also `0x7f.1`.
        let last = host.rsplit('.').next()?;
        let is_number = last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x");
        if !host.split('.').all(is_label) || is_number {
            return None;
        }
        let origin = match port.filter(|port| *port != usual) {
            Some(port) => format!("{scheme}://{host}:{port}"),
            None => format!("{scheme}://{host}"),
        };
        Some(Self {
            host_hash: Sha256::digest(host).into(),
            host: host.to_owned(),
            origin,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Es256,
    EdDsa,
    Rs256,
}

impl Algorithm {
    pub fn of(number: i32) -> Option<Self> {
        match number {
            -7 => Some(Self::Es256),
            -8 => Some(Self::EdDsa),
            -257 => Some(Self::Rs256),
            _ => None,
        }
    }

    fn verification(self) -> &'static dyn VerificationAlgorithm {
        match self {
            Self::Es256 => &ECDSA_P256_SHA256_ASN1,
            Self::EdDsa => &ED25519,
            Self::Rs256 => &RSA_PKCS1_2048_8192_SHA256,
        }
    }

    /// The key out of its SubjectPublicKeyInfo, which has to be written the one way there is.
    fn key(self, der: &[u8]) -> Result<ParsedPublicKey, Refused> {
        let of_length = |head: &[u8], length: usize| {
            der.strip_prefix(head)
                .filter(|key| key.len() == length)
                .ok_or(Refused::Key)
        };
        let key = match self {
            Self::Es256 => of_length(P256_HEAD, P256_POINT_BYTES)?,
            Self::EdDsa => of_length(ED25519_HEAD, ED25519_KEY_BYTES)?,
            Self::Rs256 => {
                // From 2048 bits on the length takes two bytes.
                let rest = der.strip_prefix(&[0x30, 0x82]).ok_or(Refused::Key)?;
                let (length, rest) = rest.split_first_chunk::<2>().ok_or(Refused::Key)?;
                let is_whole = usize::from(u16::from_be_bytes(*length)) == rest.len();
                if !is_whole || !rest.starts_with(RSA_IDENTIFIER) || der.len() > MAX_RSA_BYTES {
                    return Err(Refused::Key);
                }
                der
            }
        };
        ParsedPublicKey::new(self.verification(), key).map_err(|_| Refused::Key)
    }
}

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Nothing longer than `most` bytes is decoded.
pub fn decode(text: &str, most: usize) -> Result<Vec<u8>, Refused> {
    if text.len() > most.div_ceil(3) * 4 {
        return Err(Refused::Encoding);
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok();
    bytes
        .filter(|bytes| bytes.len() <= most)
        .ok_or(Refused::Encoding)
}

/// An identifier as the browser sends it.
pub fn credential(text: &str) -> Result<Vec<u8>, Refused> {
    let credential = decode(text, MAX_CREDENTIAL)?;
    match credential.is_empty() {
        true => Err(Refused::Credential),
        false => Ok(credential),
    }
}

/// Not `deny_unknown_fields`: browsers add some on purpose. One of these twice is an error.
#[derive(Deserialize)]
struct Said {
    #[serde(rename = "type")]
    purpose: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    cross_origin: Option<bool>,
    #[serde(rename = "topOrigin", default)]
    top_origin: Option<IgnoredAny>,
}

/// What the browser said about the page, in order but for the challenge.
pub struct Client {
    pub challenge: Vec<u8>,
    hash: [u8; 32],
}

impl Client {
    pub fn read(text: &str, purpose: Purpose, site: &Site) -> Result<Self, Refused> {
        let bytes = decode(text, MAX_CLIENT_DATA)?;
        let said: Said = serde_json::from_slice(&bytes).map_err(|_| Refused::ClientData)?;
        if said.purpose != purpose.name() {
            return Err(Refused::Purpose);
        }
        if said.origin != site.origin {
            return Err(Refused::Origin);
        }
        if said.cross_origin == Some(true) || said.top_origin.is_some() {
            return Err(Refused::CrossOrigin);
        }
        Ok(Self {
            challenge: decode(&said.challenge, MAX_CLIENT_DATA)?,
            hash: Sha256::digest(&bytes).into(),
        })
    }
}

struct Head {
    flags: u8,
    counter: u32,
}

/// What stands at the beginning of the authenticator data, both when a passkey is made and used.
fn head(data: &[u8], site: &Site) -> Result<Head, Refused> {
    let (host_hash, rest) = data
        .split_first_chunk::<32>()
        .ok_or(Refused::AuthenticatorData)?;
    let (&[flags, a, b, c, d], _) = rest
        .split_first_chunk::<5>()
        .ok_or(Refused::AuthenticatorData)?;
    if *host_hash != site.host_hash {
        return Err(Refused::Host);
    }
    if flags & USER_PRESENT == 0 {
        return Err(Refused::NotPresent);
    }
    if flags & USER_VERIFIED == 0 {
        return Err(Refused::NotVerified);
    }
    if flags & BACKED_UP != 0 && flags & BACKUP_ELIGIBLE == 0 {
        return Err(Refused::AuthenticatorData);
    }
    Ok(Head {
        flags,
        counter: u32::from_be_bytes([a, b, c, d]),
    })
}

/// A new passkey, in order.
#[derive(Debug, PartialEq, Eq)]
pub struct Made {
    pub public_key: Vec<u8>,
    pub counter: u32,
    /// Whether it may be kept in more than one place, which never changes.
    pub backup_eligible: bool,
}

/// The authenticator data and the key of a new passkey with this identifier.
pub fn check_new(
    authenticator_data: &str,
    public_key: &str,
    algorithm: i32,
    credential: &[u8],
    site: &Site,
) -> Result<Made, Refused> {
    let data = decode(authenticator_data, MAX_AUTHENTICATOR_DATA)?;
    let Head { flags, counter } = head(&data, site)?;
    if flags & ATTESTED == 0 {
        return Err(Refused::AuthenticatorData);
    }
    let named = data
        .get(HEAD_BYTES + AAGUID_BYTES..)
        .and_then(|rest| rest.split_first_chunk::<2>())
        .and_then(|(length, rest)| rest.split_at_checked(u16::from_be_bytes(*length).into()));
    let (id, key) = named.ok_or(Refused::AuthenticatorData)?;
    if id != credential {
        return Err(Refused::Credential);
    }
    // The key once more, as CBOR.
    if key.is_empty() {
        return Err(Refused::AuthenticatorData);
    }
    let public_key = decode(public_key, MAX_RSA_BYTES)?;
    Algorithm::of(algorithm)
        .ok_or(Refused::Key)?
        .key(&public_key)?;
    Ok(Made {
        public_key,
        counter,
        backup_eligible: flags & BACKUP_ELIGIBLE != 0,
    })
}

/// What was kept of a passkey when it was made.
#[derive(Clone, Copy)]
pub struct Kept<'a> {
    pub public_key: &'a [u8],
    pub algorithm: Algorithm,
    pub backup_eligible: bool,
}

/// The counter after a sign-in with the key of a passkey.
pub fn check_use(
    client: &Client,
    authenticator_data: &str,
    signature: &str,
    key: &Kept<'_>,
    site: &Site,
) -> Result<u32, Refused> {
    let data = decode(authenticator_data, MAX_AUTHENTICATOR_DATA)?;
    let Head { flags, counter } = head(&data, site)?;
    let has_more = data.len() > HEAD_BYTES;
    if flags & ATTESTED != 0 || has_more != (flags & EXTENSIONS != 0) {
        return Err(Refused::AuthenticatorData);
    }
    if (flags & BACKUP_ELIGIBLE != 0) != key.backup_eligible {
        return Err(Refused::AuthenticatorData);
    }
    let signature = decode(signature, MAX_SIGNATURE)?;
    let mut signed = data;
    signed.extend_from_slice(&client.hash);
    key.algorithm
        .key(key.public_key)?
        .verify_sig(&signed, &signature)
        .map_err(|_| Refused::Signature)?;
    Ok(counter)
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::encoding::AsDer as _;
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::rsa::KeySize;
    use aws_lc_rs::signature::{
        EcdsaKeyPair, Ed25519KeyPair, KeyPair as _, RsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING,
        RSA_PKCS1_SHA256,
    };
    use serde_json::{json, Value};

    use super::*;

    const CREDENTIAL: &[u8] = b"a credential";

    fn site() -> Site {
        Site::of("https://backup.example.org:8443").unwrap()
    }

    enum Key {
        P256(EcdsaKeyPair),
        Ed25519(Ed25519KeyPair),
        Rsa(RsaKeyPair),
    }

    impl Key {
        fn all() -> [Self; 3] {
            [
                Self::P256(EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap()),
                Self::Ed25519(Ed25519KeyPair::generate().unwrap()),
                Self::Rsa(RsaKeyPair::generate(KeySize::Rsa2048).unwrap()),
            ]
        }

        fn algorithm(&self) -> i32 {
            match self {
                Self::P256(_) => -7,
                Self::Ed25519(_) => -8,
                Self::Rsa(_) => -257,
            }
        }

        fn public(&self) -> Vec<u8> {
            match self {
                Self::P256(key) => key.public_key().as_der().unwrap().as_ref().to_vec(),
                Self::Ed25519(key) => key.public_key().as_der().unwrap().as_ref().to_vec(),
                Self::Rsa(key) => key.public_key().as_der().unwrap().as_ref().to_vec(),
            }
        }

        fn sign(&self, message: &[u8]) -> Vec<u8> {
            let random = SystemRandom::new();
            match self {
                Self::P256(key) => key.sign(&random, message).unwrap().as_ref().to_vec(),
                Self::Ed25519(key) => key.sign(message).as_ref().to_vec(),
                Self::Rsa(key) => {
                    let mut signature = vec![0; key.public_modulus_len()];
                    key.sign(&RSA_PKCS1_SHA256, &random, message, &mut signature)
                        .unwrap();
                    signature
                }
            }
        }
    }

    fn data(host: &str, flags: u8, counter: u32, rest: &[u8]) -> Vec<u8> {
        let mut data = Sha256::digest(host).to_vec();
        data.push(flags);
        data.extend(counter.to_be_bytes());
        data.extend(rest);
        data
    }

    fn attested(id: &[u8], key: &[u8]) -> Vec<u8> {
        let length = u16::try_from(id.len()).unwrap().to_be_bytes();
        [&[0; AAGUID_BYTES], length.as_slice(), id, key].concat()
    }

    fn said(change: impl FnOnce(&mut Value)) -> String {
        let mut said = json!({
            "type": "webauthn.get", "challenge": encode(b"asked"),
            "origin": "https://backup.example.org:8443", "crossOrigin": false,
        });
        change(&mut said);
        encode(said.to_string().as_bytes())
    }

    fn read(text: &str) -> Result<Vec<u8>, Refused> {
        Client::read(text, Purpose::SignIn, &site()).map(|client| client.challenge)
    }

    #[test]
    fn passkeys_belong_to_a_name_and_never_to_an_ip_address() {
        for (address, host, origin) in [
            (
                "https://Backup.Example.org",
                "backup.example.org",
                "https://backup.example.org",
            ),
            ("https://nas:443", "nas", "https://nas"),
            ("https://nas.lan:8480", "nas.lan", "https://nas.lan:8480"),
            (
                "http://localhost:8080",
                "localhost",
                "http://localhost:8080",
            ),
            ("http://localhost:80", "localhost", "http://localhost"),
        ] {
            let site = Site::of(address).unwrap();
            assert_eq!((site.host.as_str(), site.origin.as_str()), (host, origin));
        }
        for none in [
            "https://192.168.1.4:8480",
            "https://127.1",
            "https://0x7f.0x1",
            "https://[::1]:8480",
            "http://127.0.0.1:8080",
            "http://nas.lan",
            "https://nas.lan.",
            "https://",
            "https://nas:70000",
            "nas.lan",
        ] {
            assert_eq!(Site::of(none), None, "{none}");
        }
    }

    #[test]
    fn the_browser_has_to_say_the_right_things_about_the_page() {
        assert_eq!(read(&said(|_| ())).unwrap(), b"asked");
        let more = |said: &mut Value| said["other_keys_can_be_added_here"] = json!("x");
        assert_eq!(read(&said(more)).unwrap(), b"asked");
        let silent = |said: &mut Value| drop(said.as_object_mut().unwrap().remove("crossOrigin"));
        assert_eq!(read(&said(silent)).unwrap(), b"asked");

        for (key, value, why) in [
            ("type", json!("webauthn.create"), Refused::Purpose),
            ("type", json!("payment.get"), Refused::Purpose),
            ("type", Value::Null, Refused::ClientData),
            (
                "origin",
                json!("https://backup.example.org"),
                Refused::Origin,
            ),
            (
                "origin",
                json!("http://backup.example.org:8443"),
                Refused::Origin,
            ),
            ("origin", json!("https://evil.org:8443"), Refused::Origin),
            (
                "origin",
                json!("https://a.backup.example.org:8443"),
                Refused::Origin,
            ),
            (
                "origin",
                json!("https://backup.example.org:8443/"),
                Refused::Origin,
            ),
            ("crossOrigin", json!(true), Refused::CrossOrigin),
            ("topOrigin", json!("https://evil.org"), Refused::CrossOrigin),
            ("challenge", json!("not base64!"), Refused::Encoding),
            ("challenge", json!("YXNrZWQ="), Refused::Encoding),
        ] {
            let changed = said(|said| said[key] = value.clone());
            assert_eq!(read(&changed), Err(why), "{key} {value}");
        }
        let made = Client::read(&said(|_| ()), Purpose::Create, &site());
        assert_eq!(made.err(), Some(Refused::Purpose));

        let twice = r#"{"type":"webauthn.get","challenge":"YXNrZWQ","origin":"https://evil.org",
            "origin":"https://backup.example.org:8443"}"#;
        assert_eq!(read(&encode(twice.as_bytes())), Err(Refused::ClientData));
        assert_eq!(read(&encode(b"[]")), Err(Refused::ClientData));
        assert_eq!(read("%"), Err(Refused::Encoding));
        let long = said(|said| said["filler"] = json!("x".repeat(MAX_CLIENT_DATA)));
        assert_eq!(read(&long), Err(Refused::Encoding));
    }

    #[test]
    fn a_new_passkey_counts_only_when_all_of_it_fits() {
        const GOOD: u8 = USER_PRESENT | USER_VERIFIED | ATTESTED;
        let host = "backup.example.org";
        let check = |data: Vec<u8>, key: &[u8], algorithm| {
            check_new(&encode(&data), &encode(key), algorithm, CREDENTIAL, &site())
        };
        for key in Key::all() {
            let good = data(host, GOOD, 7, &attested(CREDENTIAL, b"cbor"));
            let made = check(good.clone(), &key.public(), key.algorithm()).unwrap();
            assert_eq!((made.counter, &made.public_key), (7, &key.public()));
            for other in [-7, -8, -257, -35, 0] {
                if other != key.algorithm() {
                    let refused = check(good.clone(), &key.public(), other);
                    assert_eq!(refused, Err(Refused::Key), "{other}");
                }
            }
            let mut longer = key.public();
            longer.push(0);
            assert_eq!(
                check(good.clone(), &longer, key.algorithm()),
                Err(Refused::Key)
            );
            let shorter = &longer[..longer.len() - 2];
            assert_eq!(
                check(good.clone(), shorter, key.algorithm()),
                Err(Refused::Key)
            );
        }
        let key = &Key::all()[0];
        for (data, why) in [
            (
                data("example.org", GOOD, 0, &attested(CREDENTIAL, b"k")),
                Refused::Host,
            ),
            (
                data(host, GOOD & !USER_PRESENT, 0, &attested(CREDENTIAL, b"k")),
                Refused::NotPresent,
            ),
            (
                data(host, GOOD & !USER_VERIFIED, 0, &attested(CREDENTIAL, b"k")),
                Refused::NotVerified,
            ),
            (
                data(host, GOOD & !ATTESTED, 0, &attested(CREDENTIAL, b"k")),
                Refused::AuthenticatorData,
            ),
            (
                data(host, GOOD | BACKED_UP, 0, &attested(CREDENTIAL, b"k")),
                Refused::AuthenticatorData,
            ),
            (
                data(host, GOOD, 0, &attested(b"another one", b"k")),
                Refused::Credential,
            ),
            (
                data(host, GOOD, 0, &attested(CREDENTIAL, b"")),
                Refused::AuthenticatorData,
            ),
            (
                data(host, GOOD, 0, &attested(CREDENTIAL, b"")[..20]),
                Refused::AuthenticatorData,
            ),
            (data(host, GOOD, 0, &[]), Refused::AuthenticatorData),
            (
                data(host, GOOD, 0, &[])[..36].to_vec(),
                Refused::AuthenticatorData,
            ),
            (
                data(host, GOOD, 0, &attested(CREDENTIAL, &[0; 5000])),
                Refused::Encoding,
            ),
        ] {
            assert_eq!(check(data, &key.public(), key.algorithm()), Err(why));
        }
        // A point that is not on the curve.
        let mut off = key.public();
        *off.last_mut().unwrap() ^= 1;
        let good = data(host, GOOD, 0, &attested(CREDENTIAL, b"k"));
        assert_eq!(check(good.clone(), &off, -7), Err(Refused::Key));
        let large = Key::Rsa(RsaKeyPair::generate(KeySize::Rsa4096).unwrap());
        assert!(check(good.clone(), &large.public(), -257).is_ok());
        let huge = [&[0x30, 0x82, 0x04, 0x00], RSA_IDENTIFIER, &[1; 0x400 - 15]].concat();
        assert!(check(good, &huge, -257).is_err());
    }

    #[test]
    fn a_signature_counts_only_for_exactly_what_was_signed() {
        let host = "backup.example.org";
        let site = site();
        for key in Key::all() {
            let algorithm = Algorithm::of(key.algorithm()).unwrap();
            let public = key.public();
            let kept = Kept {
                public_key: &public,
                algorithm,
                backup_eligible: false,
            };
            let client = Client::read(&said(|_| ()), Purpose::SignIn, &site).unwrap();
            let sign = |data: &[u8]| key.sign(&[data, &client.hash].concat());
            let check = |data: &[u8], signature: &[u8]| {
                let (data, signature) = (encode(data), encode(signature));
                check_use(&client, &data, &signature, &kept, &site)
            };
            let good = data(host, USER_PRESENT | USER_VERIFIED, 9, &[]);
            assert_eq!(check(&good, &sign(&good)), Ok(9));
            let more = data(host, USER_PRESENT | USER_VERIFIED | EXTENSIONS, 9, &[0xa0]);
            assert_eq!(check(&more, &sign(&more)), Ok(9));
            // One that may be kept in more than one place says so every time, and the other never.
            let synced = data(host, USER_PRESENT | USER_VERIFIED | BACKUP_ELIGIBLE, 9, &[]);
            let of_synced = Kept {
                backup_eligible: true,
                ..kept
            };
            for (data, kept, expected) in [
                (&synced, &of_synced, Ok(9)),
                (&synced, &kept, Err(Refused::AuthenticatorData)),
                (&good, &of_synced, Err(Refused::AuthenticatorData)),
            ] {
                let signature = encode(&sign(data));
                let done = check_use(&client, &encode(data), &signature, kept, &site);
                assert_eq!(done, expected);
            }

            let other = data(host, USER_PRESENT | USER_VERIFIED, 10, &[]);
            assert_eq!(check(&other, &sign(&good)), Err(Refused::Signature));
            let mut bent = sign(&good);
            *bent.last_mut().unwrap() ^= 1;
            assert_eq!(check(&good, &bent), Err(Refused::Signature));
            assert_eq!(check(&good, &[]), Err(Refused::Signature));
            assert_eq!(check(&good, &[0; 513]), Err(Refused::Encoding));
            // The same page with another challenge.
            let changed = said(|said| said["challenge"] = json!(encode(b"other")));
            let elsewhere = Client::read(&changed, Purpose::SignIn, &site).unwrap();
            let (data_text, signature) = (encode(&good), encode(&sign(&good)));
            let refused = check_use(&elsewhere, &data_text, &signature, &kept, &site);
            assert_eq!(refused, Err(Refused::Signature));
            // Somebody else's key.
            let is_same = |one: &Key| one.algorithm() == key.algorithm();
            let stranger = Key::all().into_iter().find(is_same).unwrap();
            let refused = check_use(
                &client,
                &data_text,
                &signature,
                &Kept {
                    public_key: &stranger.public(),
                    ..kept
                },
                &site,
            );
            assert_eq!(refused, Err(Refused::Signature));

            // Signed as it should be, and still not good.
            for (data, why) in [
                (
                    data("evil.org", USER_PRESENT | USER_VERIFIED, 9, &[]),
                    Refused::Host,
                ),
                (data(host, USER_VERIFIED, 9, &[]), Refused::NotPresent),
                (data(host, USER_PRESENT, 9, &[]), Refused::NotVerified),
                (
                    data(host, USER_PRESENT | USER_VERIFIED | BACKED_UP, 9, &[]),
                    Refused::AuthenticatorData,
                ),
                (
                    data(host, USER_PRESENT | USER_VERIFIED | ATTESTED, 9, &[]),
                    Refused::AuthenticatorData,
                ),
                (
                    data(host, USER_PRESENT | USER_VERIFIED, 9, &[0xa0]),
                    Refused::AuthenticatorData,
                ),
                (
                    data(host, USER_PRESENT | USER_VERIFIED | EXTENSIONS, 9, &[]),
                    Refused::AuthenticatorData,
                ),
                (good[..36].to_vec(), Refused::AuthenticatorData),
            ] {
                assert_eq!(check(&data, &sign(&data)), Err(why));
            }
        }
    }
}
