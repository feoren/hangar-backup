//! How a device shows that it still has a file, before a trial hands out what the backup holds of it.
//!
//! The key of a device alone must not open the backup: whoever stole it knows the lists, may put
//! together a file out of the chunks of others and would get it back in plain with the next trial. So
//! the server draws a random number, the agent answers with an HMAC-SHA-256 of its original under that
//! number, and the server computes the same from what it stored. The id of a chunk is no help with it.
//!
//! It is one value for the whole file: which part was wrong is never told.
//!
//! With the right one comes a [`ReadTicket`], and only with that is the file given out: whoever has
//! the same key cannot wait until the device has shown a file and read it then.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::hex;

const BLOCK: usize = 64;
const LABEL: &[u8] = b"hangar-backup file proof 1\n";

/// Answer to `GET /agent/v1/commands/{id}/proof`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRequest {
    /// Drawn for this order; the same however often the device asks.
    pub nonce: Nonce,
    /// The files of the order, in the order to try them in.
    pub files: Vec<FileToProve>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileToProve {
    pub path: String,
    /// In the backup. A file of another size has changed and need not be read.
    pub size: u64,
}

/// `POST /agent/v1/commands/{id}/proof`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileProof {
    pub path: String,
    pub proof: Proof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofAnswer {
    pub state: ProofState,
    /// Whether the trial has its files. No further one is taken.
    pub enough: bool,
    /// Only beside [`ProofState::Proven`]: what the file is read with, in [`READ_TICKETS_HEADER`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<ReadTicket>,
}

/// Goes with every request for the list or a chunk of a trial: the tickets of its files with a comma
/// between them.
pub const READ_TICKETS_HEADER: &str = "hangar-backup-read-tickets";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofState {
    /// The server is still reading its side: the device sends the same again.
    Checking,
    /// The trial may read this file.
    Proven,
    /// It may not, whatever is sent for it later.
    Refused,
}

/// Which files a trial takes: up to [`crate::ease::MAX_TRIAL_FILES`] with
/// [`crate::ease::MAX_TRIAL_BYTES`] together, or a single larger one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    pub files: usize,
    pub bytes: u64,
}

impl Taken {
    pub fn has_room_for(self, size: u64) -> bool {
        use crate::ease::{MAX_TRIAL_BYTES, MAX_TRIAL_FILES, MAX_TRIAL_FILE_BYTES};
        match self.files {
            0 => size <= MAX_TRIAL_FILE_BYTES,
            files => files < MAX_TRIAL_FILES && self.bytes.saturating_add(size) <= MAX_TRIAL_BYTES,
        }
    }

    pub fn is_enough(self) -> bool {
        self.files > 0 && !self.has_room_for(1)
    }

    pub fn add(&mut self, size: u64) {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(size);
    }
}

macro_rules! thirty_two_bytes {
    ($name:ident) => {
        impl $name {
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                struct Text<'a>(&'a [u8; 32]);
                impl fmt::Display for Text<'_> {
                    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        hex::write(f, self.0)
                    }
                }
                serializer.collect_str(&Text(&self.0))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                let bytes = hex::parse(&text);
                bytes.map(Self).ok_or_else(|| {
                    serde::de::Error::custom(concat!(
                        stringify!($name),
                        " is 64 lowercase hex digits"
                    ))
                })
            }
        }
    };
}

/// A random number that is used for one order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nonce([u8; 32]);
thirty_two_bytes!(Nonce);

/// Compared in the same time whatever it holds.
macro_rules! compared_whole {
    ($name:ident) => {
        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                let pairs = self.0.iter().zip(&other.0);
                pairs.fold(0, |differ, (a, b)| differ | (a ^ b)) == 0
            }
        }

        impl Eq for $name {}
    };
}

/// What only somebody with the content can compute.
#[derive(Debug, Clone, Copy)]
pub struct Proof([u8; 32]);
thirty_two_bytes!(Proof);
compared_whole!(Proof);

/// Reads one file of one trial. A secret: whoever has it and the key of the device gets the file in
/// plain, so it does not show in what is printed.
#[derive(Clone, Copy)]
pub struct ReadTicket([u8; 32]);
thirty_two_bytes!(ReadTicket);
compared_whole!(ReadTicket);

impl fmt::Debug for ReadTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadTicket")
    }
}

impl ReadTicket {
    /// The value of [`READ_TICKETS_HEADER`].
    pub fn join(tickets: &[Self]) -> String {
        struct Joined<'a>(&'a [ReadTicket]);
        impl fmt::Display for Joined<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                for (at, ticket) in self.0.iter().enumerate() {
                    if at > 0 {
                        f.write_str(",")?;
                    }
                    hex::write(f, &ticket.0)?;
                }
                Ok(())
            }
        }
        Joined(tickets).to_string()
    }

    /// The other way round. What is no ticket opens nothing, and more than a trial has files are not
    /// looked at.
    pub fn split(value: &str) -> Vec<Self> {
        let texts = value.split(',').take(crate::ease::MAX_TRIAL_FILES);
        texts.filter_map(hex::parse).map(Self).collect()
    }
}

/// Computes a [`Proof`], piece by piece.
#[derive(Clone)]
pub struct Prover(Hmac);

impl Prover {
    /// The size and the length of the path come first, so that no two files share a message.
    pub fn new(nonce: &Nonce, path: &str, size: u64) -> Self {
        let mut hmac = Hmac::new(&nonce.0);
        hmac.update(LABEL);
        hmac.update(&(path.len() as u64).to_be_bytes());
        hmac.update(path.as_bytes());
        hmac.update(&size.to_be_bytes());
        Self(hmac)
    }

    /// The next bytes of the content.
    pub fn update(&mut self, content: &[u8]) {
        self.0.update(content);
    }

    pub fn finish(self) -> Proof {
        Proof(self.0.finish())
    }
}

/// HMAC-SHA-256 (RFC 2104) for a key of at most one block. Written out here because the agent has the
/// hash already and nothing else needs a crate for it.
#[derive(Clone)]
struct Hmac {
    inner: Sha256,
    outer: Sha256,
}

impl Hmac {
    fn new(key: &[u8; 32]) -> Self {
        let padded = |with: u8| {
            let mut block = [with; BLOCK];
            for (slot, byte) in block.iter_mut().zip(key) {
                *slot ^= byte;
            }
            Sha256::new().chain_update(block)
        };
        Self {
            inner: padded(0x36),
            outer: padded(0x5c),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        self.inner.update(bytes);
    }

    fn finish(self) -> [u8; 32] {
        let inner = self.inner.finalize();
        self.outer.chain_update(inner).finalize().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ease::{MAX_TRIAL_BYTES, MAX_TRIAL_FILES, MAX_TRIAL_FILE_BYTES};
    use crate::ChunkId;

    fn of(nonce: u8, path: &str, content: &[u8]) -> Proof {
        let mut prover = Prover::new(&Nonce([nonce; 32]), path, content.len() as u64);
        prover.update(content);
        prover.finish()
    }

    /// Against values computed with another implementation (Python's `hmac`).
    #[test]
    fn it_is_hmac_sha_256() {
        let mut hmac = Hmac::new(&[0x0b; 32]);
        hmac.update(b"Hi ");
        hmac.update(b"There");
        let hex: String = hmac
            .finish()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            hex,
            "198a607eb44bfbc69903a0f1cf2bbdc5ba0aa3f3d9ae3c1c7a3b1696a0b68cf7"
        );
    }

    #[test]
    fn it_depends_on_the_number_the_path_and_every_byte() {
        let one = of(1, "/a", b"content");
        assert_eq!(one, of(1, "/a", b"content"));
        assert_ne!(one, of(2, "/a", b"content"));
        assert_ne!(one, of(1, "/b", b"content"));
        assert_ne!(one, of(1, "/a", b"Content"));
        assert_ne!(one, of(1, "/ac", b"ontent"));
        // Who knows only the id of the content does not get there.
        assert_ne!(one, of(1, "/a", ChunkId::of(b"content").as_bytes()));
    }

    #[test]
    fn it_goes_over_the_wire_as_hex() {
        let proof = FileProof {
            path: "/a".into(),
            proof: Proof([0xab; 32]),
        };
        let text = serde_json::to_string(&proof).unwrap();
        assert!(text.contains(&"ab".repeat(32)), "{text}");
        assert_eq!(serde_json::from_str::<FileProof>(&text).unwrap(), proof);
        let short = text.replace(&"ab".repeat(32), "ab");
        assert!(serde_json::from_str::<FileProof>(&short).is_err());
    }

    #[test]
    fn tickets_go_in_one_header_and_are_not_printed() {
        let all: Vec<ReadTicket> = (1..=3).map(|byte| ReadTicket([byte; 32])).collect();
        let value = ReadTicket::join(&all);
        assert_eq!(value.len(), 3 * 64 + 2);
        assert_eq!(ReadTicket::split(&value), all);
        assert_eq!(ReadTicket::split(&format!("x,{value}")), all);
        assert!(ReadTicket::split("").is_empty());
        assert_eq!(
            ReadTicket::split(&ReadTicket::join(&[all[0]; 99])).len(),
            MAX_TRIAL_FILES
        );
        assert!(!format!("{all:?}").contains("01"), "{all:?}");
        assert!(all[0] != all[1]);

        let answer = ProofAnswer {
            state: ProofState::Refused,
            enough: false,
            ticket: None,
        };
        let text = serde_json::to_string(&answer).unwrap();
        assert_eq!(text, r#"{"state":"refused","enough":false}"#);
        assert_eq!(serde_json::from_str::<ProofAnswer>(&text).unwrap(), answer);
    }

    #[test]
    fn a_trial_takes_a_few_small_files_or_a_single_larger_one() {
        let mut taken = Taken::default();
        assert!(!taken.is_enough());
        assert!(taken.has_room_for(MAX_TRIAL_FILE_BYTES));
        assert!(!taken.has_room_for(MAX_TRIAL_FILE_BYTES + 1));
        taken.add(MAX_TRIAL_BYTES - 1);
        assert!(!taken.is_enough());
        assert!(taken.has_room_for(1) && !taken.has_room_for(2));
        taken.add(1);
        assert!(taken.is_enough());
        let mut many = Taken::default();
        (0..MAX_TRIAL_FILES).for_each(|_| many.add(1));
        assert!(many.is_enough());
    }
}
