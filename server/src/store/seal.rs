//! Encryption of everything that rests on the disk: version byte, 24 random bytes, then the
//! zstd-compressed bytes under AES-256-GCM. The associated data is the version byte and a context
//! that says what this is, so nothing sealed opens in another place.
//!
//! The random bytes are not the nonce: AES-GCM has room for 12, too few to draw at random for every
//! object there will ever be. Instead key and nonce of each object are derived from them (HKDF), so
//! no key is ever used twice.
//!
//! Version 1 was XChaCha20-Poly1305 with the random bytes as its nonce. It still opens.

use std::io::{self, Read as _};

use aws_lc_rs::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use super::key::MasterKey;

const VERSION: u8 = 2;
const XCHACHA: u8 = 1;
const SALT_BYTES: usize = 24;
const HEADER_BYTES: usize = 1 + SALT_BYTES;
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

    /// The key and nonce for one object.
    fn cipher(&self, salt: &[u8; SALT_BYTES]) -> (LessSafeKey, Nonce) {
        let mut derived = Zeroizing::new([0; 32 + 12]);
        Hkdf::<Sha256>::new(Some(salt), self.key.as_ref())
            .expand(b"hangar-backup/v2/object", derived.as_mut())
            .expect("HKDF-SHA-256 gives up to 8160 bytes");
        let (key, nonce) = derived.split_at(32);
        let key = UnboundKey::new(&AES_256_GCM, key).expect("the key has the length of AES-256");
        let nonce = Nonce::try_assume_unique_for_key(nonce).expect("the nonce has 12 bytes");
        (LessSafeKey::new(key), nonce)
    }

    pub fn seal(&self, context: &[u8], plain: &[u8]) -> Result<Vec<u8>, SealError> {
        let packed = zstd::bulk::compress(plain, COMPRESSION_LEVEL)?;
        let mut salt = [0; SALT_BYTES];
        getrandom::fill(&mut salt).map_err(|_| SealError::Random)?;
        let mut sealed = Vec::with_capacity(OVERHEAD_BYTES + packed.len());
        sealed.push(VERSION);
        sealed.extend_from_slice(&salt);
        sealed.extend_from_slice(&packed);
        let (key, nonce) = self.cipher(&salt);
        let data = Aad::from(associated_data(VERSION, context));
        let tag = key
            .seal_in_place_separate_tag(nonce, data, &mut sealed[HEADER_BYTES..])
            .map_err(|_| io::Error::other("encryption failed"))?;
        sealed.extend_from_slice(tag.as_ref());
        Ok(sealed)
    }

    /// `None` unless `sealed` is whole, was sealed for `context` and holds at most `max_bytes`.
    pub fn open(&self, context: &[u8], sealed: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
        let (&version, rest) = sealed.split_first()?;
        let (salt, encrypted) = rest.split_first_chunk::<SALT_BYTES>()?;
        let data = associated_data(version, context);
        let packed = match version {
            VERSION => {
                let (key, nonce) = self.cipher(salt);
                let mut packed = encrypted.to_vec();
                let len = key
                    .open_in_place(nonce, Aad::from(data), &mut packed)
                    .ok()?
                    .len();
                packed.truncate(len);
                packed
            }
            XCHACHA => XChaCha20Poly1305::new((&*self.key).into())
                .decrypt(
                    &XNonce::from(*salt),
                    Payload {
                        msg: encrypted,
                        aad: &data,
                    },
                )
                .ok()?,
            _ => return None,
        };
        // The frame says how much is in it. Growing step by step takes up to twice that.
        let len = zstd::zstd_safe::get_frame_content_size(&packed).ok()?;
        let len = usize::try_from(len.unwrap_or(0)).ok()?;
        if len > max_bytes {
            return None;
        }
        let mut plain = Vec::with_capacity(len);
        zstd::stream::read::Decoder::new(packed.as_slice())
            .ok()?
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut plain)
            .ok()?;
        (plain.len() <= max_bytes).then_some(plain)
    }
}

/// Whether this was sealed the way it is done now.
pub fn is_current(sealed: &[u8]) -> bool {
    sealed.first() == Some(&VERSION)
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

    #[test]
    fn it_takes_the_memory_of_what_is_in_it() {
        let seal = Seal::new(&MasterKey::generate().unwrap(), "chunk");
        for len in [0, 1, 5000, 3_000_001] {
            let sealed = seal.seal(b"1", &vec![7; len]).unwrap();
            let plain = seal.open(b"1", &sealed, 64 << 20).unwrap();
            assert_eq!((plain.len(), plain.capacity()), (len, len));
        }
    }

    #[test]
    fn equal_content_is_sealed_differently_each_time() {
        let seal = Seal::new(&MasterKey::generate().unwrap(), "chunk");
        let sealed = [(); 2].map(|()| seal.seal(b"1", b"plain").unwrap());
        assert!(sealed.iter().all(|sealed| is_current(sealed)));
        assert_ne!(sealed[0][1..HEADER_BYTES], sealed[1][1..HEADER_BYTES]);
        assert_ne!(sealed[0][HEADER_BYTES..], sealed[1][HEADER_BYTES..]);
    }

    /// What version 2 wrote once. It must open for as long as there are backups.
    #[test]
    fn a_sealed_text_stays_readable() {
        let key = MasterKey::from_recovery_key(
            "HBK1-0707-0707-0707-0707-0707-0707-0707-0707\
             -0707-0707-0707-0707-0707-0707-0707-0707-9363-CAE7",
        )
        .unwrap();
        let sealed: Vec<u8> = "025d947a78748bcf444ecf60b2bdb3d00db27291c59b0c2b72ad086cc898d67f4e3acd72332e47778d61808894ca4005b11fa961cef44196e214a74f42bd"
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let plain = Seal::new(&key, "chunk").open(b"ctx", &sealed, 100);
        assert_eq!(plain.unwrap(), b"known answer");
    }

    /// The byte that names the version does not turn one way of sealing into the other.
    #[test]
    fn the_version_cannot_be_exchanged() {
        let seal = Seal::new(&MasterKey::generate().unwrap(), "chunk");
        let mut sealed = seal.seal(b"1", b"plain").unwrap();
        for version in [0, XCHACHA, 3] {
            sealed[0] = version;
            assert_eq!(seal.open(b"1", &sealed, 5), None, "{version}");
        }
    }
}
