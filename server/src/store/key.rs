//! The master key: one random secret in the config folder that opens every backup. Everything else
//! is derived from it, one key per purpose.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::files;

pub const KEY_FILE: &str = "master.key";
const PREFIX: &str = "HBK1";
const KEY_BYTES: usize = 32;
/// Finds typing errors in a recovery key; it protects nothing.
const CHECK_BYTES: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("the key file {0} is missing, but there are backups it belongs to; put the saved recovery key into this file")]
    Missing(PathBuf),
    #[error("the key file {0} does not hold a valid recovery key")]
    Invalid(PathBuf),
    #[error(
        "the key file {0} belongs to other backups; put the saved recovery key into this file"
    )]
    Wrong(PathBuf),
    #[error("the system has no random numbers")]
    Random,
    #[error("the key file {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

/// Never printed: `Debug` hides it, and it is wiped on drop.
pub(super) struct MasterKey(Zeroizing<[u8; KEY_BYTES]>);

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(hidden)")
    }
}

impl MasterKey {
    pub(super) fn generate() -> Result<Self, KeyError> {
        let mut bytes = Zeroizing::new([0; KEY_BYTES]);
        getrandom::fill(bytes.as_mut()).map_err(|_| KeyError::Random)?;
        Ok(Self(bytes))
    }

    /// The key for one purpose. The label separates them, so none tells anything about another.
    pub(super) fn derive(&self, purpose: &str) -> Zeroizing<[u8; 32]> {
        let label = format!("hangar-backup/v1/{purpose}");
        let mut key = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(None, self.0.as_ref())
            .expand(label.as_bytes(), key.as_mut())
            .expect("HKDF-SHA-256 gives up to 8160 bytes");
        key
    }

    /// Names the key without telling it, to notice a wrong one before anything is read or written.
    pub(super) fn id(&self) -> [u8; 32] {
        *self.derive("key-id")
    }

    /// See `StartedRun::chunk_seed`.
    pub(super) fn chunk_seed(&self) -> u64 {
        let mut seed = [0; 8];
        seed.copy_from_slice(&self.derive("chunk-seed")[..8]);
        u64::from_be_bytes(seed)
    }

    /// The key as the admin saves it and as the key file holds it: `HBK1-` and groups of four hex
    /// digits, the last two groups are a checksum.
    pub(super) fn to_recovery_key(&self) -> Zeroizing<String> {
        let mut text = Zeroizing::new(String::with_capacity(100));
        text.push_str(PREFIX);
        let check = checksum(&self.0);
        for (index, byte) in self.0.iter().chain(&check).enumerate() {
            if index % 2 == 0 {
                text.push('-');
            }
            for digit in [byte >> 4, byte & 15] {
                text.push(char::from(b"0123456789ABCDEF"[usize::from(digit)]));
            }
        }
        text
    }

    /// Reads a recovery key; dashes, spaces and lower case do not matter.
    pub(super) fn from_recovery_key(text: &str) -> Option<Self> {
        // Reserved up front: a growing string would leave copies of the key behind.
        let mut plain = Zeroizing::new(String::with_capacity(text.len()));
        plain.extend(
            text.chars()
                .filter(|c| *c != '-' && !c.is_whitespace())
                .map(|c| c.to_ascii_uppercase()),
        );
        let digits = plain.strip_prefix(PREFIX)?;
        if digits.len() != 2 * (KEY_BYTES + CHECK_BYTES) {
            return None;
        }
        let mut bytes = Zeroizing::new([0u8; KEY_BYTES + CHECK_BYTES]);
        for (slot, pair) in bytes.iter_mut().zip(digits.as_bytes().as_chunks::<2>().0) {
            let digit = |byte: u8| char::from(byte).to_digit(16).map(|value| value as u8);
            *slot = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        let mut key = Zeroizing::new([0; KEY_BYTES]);
        key.copy_from_slice(&bytes[..KEY_BYTES]);
        (checksum(&key) == bytes[KEY_BYTES..]).then_some(Self(key))
    }

    /// `None` when there is no key file.
    pub(super) fn load(folder: &Path) -> Result<Option<Self>, KeyError> {
        let path = folder.join(KEY_FILE);
        #[cfg(unix)]
        if is_open_to_others(&path) {
            eprintln!(
                "warning: other users of this system can read {}, the key of all backups; allow it only to the user of the server (chmod 600)",
                path.display()
            );
        }
        match fs::read_to_string(&path).map(Zeroizing::new) {
            Ok(text) => match Self::from_recovery_key(&text) {
                Some(key) => Ok(Some(key)),
                None => Err(KeyError::Invalid(path)),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                Err(KeyError::Invalid(path))
            }
            Err(source) => Err(KeyError::Io { path, source }),
        }
    }

    /// Writes the key file of a new server, complete or not at all. Only for a folder without one.
    pub(super) fn save(&self, folder: &Path) -> Result<(), KeyError> {
        let path = folder.join(KEY_FILE);
        let mut text = self.to_recovery_key();
        text.push('\n');
        files::write_secret(&path, text.as_bytes()).map_err(|source| KeyError::Io {
            path: path.clone(),
            source,
        })
    }
}

/// What the server writes itself is closed; a file that was copied back may not be. Only a warning: a
/// server that does not start makes no backups.
#[cfg(unix)]
fn is_open_to_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o077 != 0)
}

fn checksum(key: &[u8; KEY_BYTES]) -> [u8; CHECK_BYTES] {
    let digest = Sha256::new()
        .chain_update(b"hangar-backup recovery key")
        .chain_update(key)
        .finalize();
    let mut check = [0; CHECK_BYTES];
    check.copy_from_slice(&digest[..CHECK_BYTES]);
    check
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovery_key_comes_back_and_typing_errors_are_found() {
        let key = MasterKey::generate().unwrap();
        let text = key.to_recovery_key();
        let sloppy = format!("  {}\n", text.to_lowercase().replace('-', " "));
        assert_eq!(
            MasterKey::from_recovery_key(&sloppy).unwrap().0,
            key.0,
            "spelling does not matter"
        );
        // Every single wrong digit is noticed.
        for index in PREFIX.len()..text.len() {
            let mut wrong: Vec<char> = text.chars().collect();
            if wrong[index] == '-' {
                continue;
            }
            wrong[index] = if wrong[index] == '0' { '1' } else { '0' };
            let wrong: String = wrong.into_iter().collect();
            assert!(MasterKey::from_recovery_key(&wrong).is_none(), "{index}");
        }
        for broken in ["", "HBK1", &text[..text.len() - 1], &format!("{}0", *text)] {
            assert!(MasterKey::from_recovery_key(broken).is_none(), "{broken}");
        }
    }

    #[test]
    fn purposes_have_keys_of_their_own_and_debug_tells_none() {
        let key = MasterKey(Zeroizing::new([7; KEY_BYTES]));
        assert_ne!(key.derive("chunk"), key.derive("page"));
        assert_ne!(key.derive("key-id").as_ref(), &[7; 32]);
        assert_eq!(format!("{key:?}"), "MasterKey(hidden)");
    }

    /// A change here makes every existing backup unreadable.
    #[test]
    fn derivation_and_recovery_key_stay_as_they_are() {
        let key = MasterKey(Zeroizing::new([7; KEY_BYTES]));
        for (purpose, expected) in [
            (
                "chunk",
                "6446819b44ef06f1feb587c56b7821adb527ecb410f0b95cf5613f1a1f0753bb",
            ),
            (
                "chunk-name",
                "0469f4f4f8c429bc815380225cd3b5e5caef9a24a7090b7686aff61d646c0793",
            ),
            (
                "page",
                "4eab38b13e306871a927e07b11add3212b4e207b37eafc8d37b4de41f169f73c",
            ),
            (
                "page-name",
                "813f2f44a7d4b6978196d6ff9e534157375c62d8695044f25dfb466e7ee54c27",
            ),
            (
                "key-id",
                "226f80beaae3458c493a675c0f7993893e16ead2ddf07f81f244f077601dadf1",
            ),
        ] {
            let derived = key.derive(purpose);
            let hex: String = derived.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(hex, expected, "{purpose}");
        }
        assert_eq!(key.id(), *key.derive("key-id"));
        assert_eq!(key.to_recovery_key().as_str(), "HBK1-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-0707-9363-CAE7");
    }

    #[cfg(unix)]
    #[test]
    fn a_key_others_can_read_is_noticed() {
        use std::os::unix::fs::PermissionsExt as _;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/.tmp/server/key-mode");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "x").unwrap();
        for (mode, open) in [(0o600, false), (0o400, false), (0o640, true), (0o604, true)] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(is_open_to_others(&path), open, "{mode:o}");
        }
        fs::remove_file(&path).unwrap();
        assert!(!is_open_to_others(&path));
    }
}
