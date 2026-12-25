//! An authenticator with a key of its own, and what the browser makes of its answers.

use aws_lc_rs::digest;
use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{EcdsaKeyPair, KeyPair as _, ECDSA_P256_SHA256_ASN1_SIGNING};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde_json::{json, Value};

use super::{Answer, Server};

pub const HOST: &str = "backup.test";
pub const ORIGIN: &str = "https://backup.test";
/// Somebody is there and was checked.
pub const CHECKED: u8 = 0x05;
const ATTESTED: u8 = 0x40;

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn sha256(bytes: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, bytes).as_ref().to_vec()
}

/// What an attacker or a broken authenticator could make different.
#[derive(Clone)]
pub struct Said {
    pub kind: &'static str,
    pub origin: &'static str,
    pub host: &'static str,
    pub cross: Value,
    pub flags: u8,
    pub counter: u32,
}

impl Said {
    pub fn making() -> Self {
        Self {
            kind: "webauthn.create",
            flags: CHECKED | ATTESTED,
            ..Self::using(0)
        }
    }

    pub fn using(counter: u32) -> Self {
        Self {
            kind: "webauthn.get",
            origin: ORIGIN,
            host: HOST,
            cross: json!(false),
            flags: CHECKED,
            counter,
        }
    }

    fn client_data(&self, challenge: &Value) -> Vec<u8> {
        let said = json!({
            "type": self.kind, "challenge": challenge, "origin": self.origin,
            "crossOrigin": self.cross,
        });
        said.to_string().into_bytes()
    }

    fn head(&self) -> Vec<u8> {
        let mut data = sha256(self.host.as_bytes());
        data.push(self.flags);
        data.extend(self.counter.to_be_bytes());
        data
    }
}

pub struct Authenticator {
    key: EcdsaKeyPair,
    pub credential: Vec<u8>,
}

impl Authenticator {
    pub fn new(credential: &[u8]) -> Self {
        Self {
            key: EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).unwrap(),
            credential: credential.to_vec(),
        }
    }

    /// What `POST /passkeys` takes.
    pub fn make(&self, challenge: &Value, name: &str, said: &Said) -> Value {
        let mut data = said.head();
        data.extend([0; 16]);
        data.extend(u16::try_from(self.credential.len()).unwrap().to_be_bytes());
        data.extend(&self.credential);
        data.extend(b"the key as CBOR");
        json!({
            "name": name, "credential": encode(&self.credential),
            "client_data": encode(&said.client_data(challenge)),
            "authenticator_data": encode(&data),
            "public_key": encode(self.key.public_key().as_der().unwrap().as_ref()),
            "algorithm": -7,
        })
    }

    /// What `POST /passkeys/login` takes.
    pub fn answer(&self, challenge: &Value, said: &Said) -> Value {
        let (client_data, data) = (said.client_data(challenge), said.head());
        let signed = [data.as_slice(), &sha256(&client_data)].concat();
        let signature = self.key.sign(&SystemRandom::new(), &signed).unwrap();
        json!({
            "credential": encode(&self.credential), "client_data": encode(&client_data),
            "authenticator_data": encode(&data), "signature": encode(signature.as_ref()),
        })
    }
}

impl Server {
    pub async fn begin_passkey(&self, cookie: &str, password: &str) -> Answer {
        let body = json!({ "password": password });
        self.post("/passkeys/begin", cookie, body).await
    }

    /// The id of the new passkey.
    pub async fn add_passkey(&self, cookie: &str, password: &str, of: &Authenticator) -> i64 {
        let begun = self.begin_passkey(cookie, password).await;
        assert_eq!(begun.status, 200, "{}", begun.text);
        let made = of.make(&begun.body["challenge"], "Phone", &Said::making());
        let saved = self.post("/passkeys", cookie, made).await;
        assert_eq!(saved.status, 200, "{}", saved.text);
        saved.body["id"].as_i64().unwrap()
    }

    pub async fn passkey_challenge(&self) -> Value {
        let asked = self.post("/passkeys/challenge", "", json!({})).await;
        assert_eq!(asked.status, 200, "{}", asked.text);
        assert_eq!(asked.body["host"], HOST);
        asked.body["challenge"].clone()
    }

    pub async fn passkey_login(&self, with: &Authenticator, said: &Said) -> Answer {
        let challenge = self.passkey_challenge().await;
        let body = with.answer(&challenge, said);
        self.post("/passkeys/login", "", body).await
    }
}
