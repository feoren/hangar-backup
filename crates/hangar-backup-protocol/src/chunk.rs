//! Chunks: the pieces file contents are split into. A chunk is named by the SHA-256 of its plain
//! bytes, so equal content is stored once, whatever file, device or backup it came from.

use std::fmt;
use std::str::FromStr;

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

/// Content-defined chunking: a cut never comes before the minimum nor after the maximum.
pub const MIN_CHUNK_BYTES: u32 = 256 * 1024;
pub const TARGET_CHUNK_BYTES: u32 = 1024 * 1024;
pub const MAX_CHUNK_BYTES: u32 = 4 * 1024 * 1024;

/// SHA-256 of a chunk's plain bytes; 64 lowercase hex digits on the wire.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkId([u8; 32]);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a chunk id is 64 lowercase hex digits")]
pub struct ChunkIdError;

impl ChunkId {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for ChunkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ChunkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChunkId({self})")
    }
}

impl FromStr for ChunkId {
    type Err = ChunkIdError;

    fn from_str(text: &str) -> Result<Self, ChunkIdError> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            _ => Err(ChunkIdError),
        };
        if text.len() != 64 {
            return Err(ChunkIdError);
        }
        let mut id = [0u8; 32];
        for (slot, pair) in id.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
            *slot = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Ok(Self(id))
    }
}

impl Serialize for ChunkId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ChunkId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

/// One chunk of a file, in file order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkRef {
    pub id: ChunkId,
    /// Plain bytes, 1 to [`MAX_CHUNK_BYTES`].
    pub len: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_the_sha256_in_lowercase_hex() {
        let id = ChunkId::of(b"abc");
        let text = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(id.to_string(), text);
        assert_eq!(text.parse(), Ok(id));
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{text}\""));
    }

    #[test]
    fn other_spellings_are_refused() {
        let upper = ChunkId::of(b"abc").to_string().to_uppercase();
        for text in [
            "",
            "ab",
            "../../etc/passwd",
            upper.as_str(),
            &"g".repeat(64),
            &"ä".repeat(32),
        ] {
            assert_eq!(text.parse::<ChunkId>(), Err(ChunkIdError), "{text}");
        }
    }
}
