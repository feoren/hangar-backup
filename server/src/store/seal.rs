//! Encryption of everything that rests on the disk: version byte, 24 byte random nonce,
//! XChaCha20-Poly1305 over the zstd-compressed bytes. The associated data is the version byte and
//! a context that says what this is, so nothing sealed opens in another place.

use std::io::{self, Read as _};

use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use super::key::MasterKey;

const VERSION: u8 = 1;
const NONCE_BYTES: usize = 24;
const HEADER_BYTES: usize = 1 + NONCE_BYTES;
const TAG_BYTES: usize = 16;
/// What sealing adds to the compressed bytes.
pub const OVERHEAD_BYTES: usize = HEADER_BYTES + TAG_BYTES;
const COMPRESSION_LEVEL: i32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("the system has no random numbers")]
    Random,
    #[error("encrypting: {0}")]
    Io(#[from] io::Error),
}

pub struct Seal {
    key: Zeroizing<[u8; 32]>,
}

impl Seal {
    /// `purpose` separates the keys.
    pub(super) fn new(key: &MasterKey, purpose: &str) -> Self {
        Self {
            key: key.derive(purpose),
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.key).into())
    }

    pub fn seal(&self, context: &[u8], plain: &[u8]) -> Result<Vec<u8>, SealError> {
        let packed = zstd::bulk::compress(plain, COMPRESSION_LEVEL)?;
        let mut nonce = [0; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| SealError::Random)?;
        let encrypted = self
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &packed,
                    aad: &associated_data(VERSION, context),
                },
            )
            .map_err(|_| io::Error::other("encryption failed"))?;
        let mut sealed = Vec::with_capacity(HEADER_BYTES + encrypted.len());
        sealed.push(VERSION);
        sealed.extend_from_slice(&nonce);
        sealed.extend_from_slice(&encrypted);
        Ok(sealed)
    }

    /// `None` unless `sealed` is whole, was sealed for `context` and holds at most `max_bytes`.
    pub fn open(&self, context: &[u8], sealed: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
        let (&version, rest) = sealed.split_first()?;
        if version != VERSION {
            return None;
        }
        let (nonce, encrypted) = rest.split_first_chunk::<NONCE_BYTES>()?;
        let packed = self
            .cipher()
            .decrypt(
                &XNonce::from(*nonce),
                Payload {
                    msg: encrypted,
                    aad: &associated_data(version, context),
                },
            )
            .ok()?;
        let mut plain = Vec::new();
        zstd::stream::read::Decoder::new(packed.as_slice())
            .ok()?
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut plain)
            .ok()?;
        (plain.len() <= max_bytes).then_some(plain)
    }
}

fn associated_data(version: u8, context: &[u8]) -> Vec<u8> {
    [&[version], context].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_only_whole_and_only_in_its_place() {
        let key = MasterKey::generate().unwrap();
        let seal = Seal::new(&key, "command");
        let sealed = seal.seal(b"1", b"plain").unwrap();
        assert_eq!(seal.open(b"1", &sealed, 5).unwrap(), b"plain");
        assert_eq!(seal.open(b"1", &sealed, 4), None, "too long");
        assert_eq!(seal.open(b"2", &sealed, 5), None, "another place");
        assert_eq!(seal.open(b"1", &sealed[1..], 5), None, "cut");
        let other = Seal::new(&key, "chunk");
        assert_eq!(other.open(b"1", &sealed, 5), None, "another purpose");
    }
}
