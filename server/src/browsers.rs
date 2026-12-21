//! Browsers the admin signed in with before. After every right password the browser gets a cookie
//! the server signs: a random id and an HMAC over it and the hash of the password. With it, its
//! attempts count on their own ([`crate::attempts`]), so whoever guesses from the same address
//! cannot keep the admin out. A new password makes every earlier cookie worthless; the database
//! keeps nothing of them.

use std::fmt::Write as _;

use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::attempts::BrowserId;
use crate::secret::NoRandomness;
use crate::store::Store;

pub const COOKIE: &str = "hangar_backup_browser";
/// The longest browsers keep a cookie (RFC 6265bis).
pub const LIFE_SECONDS: i64 = 400 * 24 * 60 * 60;

const LABEL: &[u8] = b"hangar-backup/known-browser/v1";
const ID_BYTES: usize = 16;
const MAC_BYTES: usize = 32;

pub struct KnownBrowsers {
    key: Zeroizing<[u8; 32]>,
}

impl KnownBrowsers {
    pub fn new(key: Zeroizing<[u8; 32]>) -> Self {
        Self { key }
    }

    /// With the key the store derives for this.
    pub fn of(store: &Store) -> Self {
        Self::new(store.mac_key("known-browser"))
    }

    fn mac(&self, id: &BrowserId, password_hash: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.key.as_ref())
            .expect("HMAC takes a key of any length");
        mac.update(LABEL);
        mac.update(id);
        mac.update(password_hash);
        mac
    }

    /// The value of the cookie for a browser that has just shown the password whose hash this is.
    pub fn issue(&self, password_hash: &[u8]) -> Result<String, NoRandomness> {
        let mut id: BrowserId = [0; ID_BYTES];
        getrandom::fill(&mut id).map_err(|_| NoRandomness)?;
        let tag = self.mac(&id, password_hash).finalize().into_bytes();
        let mut text = String::with_capacity(2 * (ID_BYTES + MAC_BYTES) + 1);
        for byte in id {
            // Writing to a string cannot fail.
            let _ = write!(text, "{byte:02x}");
        }
        text.push('.');
        for byte in tag {
            let _ = write!(text, "{byte:02x}");
        }
        Ok(text)
    }

    /// The browser, if the cookie is one the server signed for the password it has now. Compares
    /// in constant time.
    pub fn check(&self, value: &str, password_hash: &[u8]) -> Option<BrowserId> {
        let (id, tag) = value.split_once('.')?;
        let id: BrowserId = from_hex(id)?;
        let tag: [u8; MAC_BYTES] = from_hex(tag)?;
        self.mac(&id, password_hash).verify_slice(&tag).ok()?;
        Some(id)
    }
}

fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    // `from_str_radix` also takes a sign: "+f" would be a second spelling of "0f".
    if text.len() != 2 * N || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0; N];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, pair) in bytes.iter_mut().zip(pairs) {
        let pair = std::str::from_utf8(pair).ok()?;
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cookie_signed_for_this_password_names_a_browser() {
        let browsers = KnownBrowsers::new(Zeroizing::new([3; 32]));
        let cookie = browsers.issue(b"hash").unwrap();
        let id = browsers.check(&cookie, b"hash").unwrap();
        assert_eq!(cookie.len(), 2 * (ID_BYTES + MAC_BYTES) + 1);
        assert_ne!(browsers.issue(b"hash").unwrap(), cookie);
        assert_eq!(browsers.check(&cookie, b"new hash"), None);
        let other_key = KnownBrowsers::new(Zeroizing::new([4; 32]));
        assert_eq!(other_key.check(&cookie, b"hash"), None);
        // Another id with the same tag.
        let mut forged = cookie.clone();
        forged.replace_range(0..2, if &cookie[0..2] == "00" { "01" } else { "00" });
        assert_eq!(browsers.check(&forged, b"hash"), None);
        for broken in ["", ".", "zz.zz", &cookie[1..], &format!("{cookie}0")] {
            assert_eq!(browsers.check(broken, b"hash"), None, "{broken}");
        }
        assert_eq!(id.len(), ID_BYTES);
    }

    #[test]
    fn hex_has_one_spelling_only() {
        assert_eq!(from_hex::<1>("0f"), Some([15]));
        assert_eq!(from_hex::<1>("+f"), None);
        assert_eq!(from_hex::<1>("-0"), None);
    }
}
