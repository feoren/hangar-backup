//! Members and their second factors, as the web interface makes them.

use aws_lc_rs::hmac;
use serde_json::{json, Value};

use super::{Answer, Server};

pub const MEMBER_PASSWORD: &str = "a password of her own";

pub fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// What the app on the phone shows, worked out from the text the server gave it.
pub fn app_code(secret: &str, at_ms: i64) -> String {
    let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bits: String = secret
        .chars()
        .map(|letter| format!("{:05b}", letters.find(letter).unwrap()))
        .collect();
    let key: Vec<u8> = (0..bits.len() / 8)
        .map(|at| u8::from_str_radix(&bits[at * 8..at * 8 + 8], 2).unwrap())
        .collect();
    assert_eq!(key.len(), 20);
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
    let tag = hmac::sign(&key, &(at_ms / 30_000).to_be_bytes());
    let tag = tag.as_ref();
    let at = usize::from(tag[19] & 15);
    let number = u32::from_be_bytes(tag[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
    format!("{:06}", number % 1_000_000)
}

/// The value of the cookie of a known browser in an answer, as the browser sends it back.
pub fn known_browser(answer: &Answer) -> String {
    let mut lines = answer.head.lines().filter_map(|line| line.split_once(": "));
    let (_, value) = lines
        .find(|(_, value)| value.starts_with("__Secure-hangar_backup_browser="))
        .expect("a cookie of the browser");
    value.split(';').next().unwrap().to_owned()
}

impl Server {
    pub async fn post(&self, path: &str, cookie: &str, body: Value) -> Answer {
        self.web("POST", path, cookie, body).await
    }

    pub async fn get(&self, path: &str, cookie: &str) -> Answer {
        self.web("GET", path, cookie, Value::Null).await
    }

    pub async fn sign_in(&self, name: &str, password: &str) -> Answer {
        let body = json!({ "name": name, "password": password });
        self.post("/login", "", body).await
    }

    pub async fn join(&self, code: &str, password: &str) -> Answer {
        let body = json!({ "code": code, "password": password });
        self.post("/join", "", body).await
    }

    /// The id and the code of the invite.
    pub async fn add_member(&self, admin: &str, name: &str, devices: &[i64]) -> (i64, String) {
        let body = json!({ "name": name, "devices": devices, "password": super::PASSWORD });
        let answer = self.post("/members", admin, body).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        let code = answer.body["code"].as_str().unwrap().to_owned();
        (answer.body["member_id"].as_i64().unwrap(), code)
    }

    /// The id and the session of a member with [`MEMBER_PASSWORD`].
    pub async fn member(&self, admin: &str, name: &str, devices: &[i64]) -> (i64, String) {
        let (id, code) = self.add_member(admin, name, devices).await;
        let joined = self.join(&code, MEMBER_PASSWORD).await;
        assert_eq!(joined.status, 200, "{}", joined.text);
        (id, joined.cookie())
    }

    /// Turns the second factor on: the secret and the recovery codes.
    pub async fn turn_on(&self, cookie: &str, password: &str) -> (String, Vec<String>) {
        let password = json!({ "password": password });
        let begun = self.post("/second-factor/begin", cookie, password).await;
        let secret = begun.body["secret"].as_str().unwrap().to_owned();
        // The step before, so the tests can still use the one of now.
        let code = json!({ "code": app_code(&secret, now_ms() - 30_000) });
        let confirmed = self.post("/second-factor/confirm", cookie, code).await;
        assert_eq!(confirmed.status, 200);
        let codes = serde_json::from_value(confirmed.body["codes"].clone()).unwrap();
        (secret, codes)
    }
}
