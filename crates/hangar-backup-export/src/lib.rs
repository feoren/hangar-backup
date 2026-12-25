//! The file a backup, or a folder of it, is taken along in: a ZIP, encrypted with a password. The server
//! writes it and the agent opens it, without a server. `docs/export-format.md` describes it so that
//! other programs can as well.
//!
//! The content goes in pieces that are encrypted on their own (STREAM: Hoang, Reyhanitabar, Rogaway
//! and Vizár, 2015). The nonce of each says which one it is and whether it is the last, and each is
//! bound to the head of the file: one that is changed, missing, added or in another place fits nowhere.

use std::io::{self, Read, Write};

use argon2::{Algorithm, Argon2, Params, Version};
use aws_lc_rs::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use zeroize::Zeroizing;

/// What a name of such a file ends with, after a dot.
pub const EXTENSION: &str = "hbexport";

const MAGIC: [u8; 8] = *b"HBEXPORT";
const VERSION: u32 = 1;
const SALT_BYTES: usize = 16;
const HEAD_BYTES: usize = MAGIC.len() + 4 * 4 + SALT_BYTES;
/// Of the content in one piece; only the last has less.
const PIECE: usize = 64 * 1024;
const TAG_BYTES: usize = 16;
const SEALED: usize = PIECE + TAG_BYTES;

/// What it costs to make the key from a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Costs {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
}

/// The second choice of RFC 9106: the file is out of the server's hands, so whoever has it can guess as
/// long as they like.
const COSTS: Costs = Costs {
    memory_kib: 64 * 1024,
    passes: 3,
    lanes: 4,
};
/// Of a file somebody else may have written: enough to be worth something, and no more than any
/// computer has.
const MIN_MEMORY_KIB: u32 = 19 * 1024;
const MAX_MEMORY_KIB: u32 = 1024 * 1024;
const MAX_PASSES: u32 = 16;
const MAX_LANES: u32 = 16;

impl Costs {
    fn is_usual(self) -> bool {
        (MIN_MEMORY_KIB..=MAX_MEMORY_KIB).contains(&self.memory_kib)
            && (1..=MAX_PASSES).contains(&self.passes)
            && (1..=MAX_LANES).contains(&self.lanes)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SealError {
    #[error("the system has no random numbers")]
    Random,
    #[error("a key could not be made from the password")]
    Key,
    #[error("the content could not be encrypted")]
    Cipher,
    /// 256 TiB.
    #[error("the content is too long for one file")]
    TooLong,
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("this is not an export of Hangar Backup")]
    NotAnExport,
    #[error("this export was made by a newer version of Hangar Backup")]
    Newer,
    #[error("the beginning of the export is damaged")]
    Costs,
    #[error("a key could not be made from the password")]
    Key,
    /// Nothing tells the two apart.
    #[error("the password is wrong, or the beginning of the export is damaged")]
    Password,
    #[error("the export is damaged or was cut off")]
    Damaged,
    #[error("the export cannot be read: {0}")]
    Read(io::Error),
    #[error("the content cannot be written: {0}")]
    Write(io::Error),
}

struct Head {
    costs: Costs,
    salt: [u8; SALT_BYTES],
}

impl Head {
    fn to_bytes(&self) -> [u8; HEAD_BYTES] {
        let mut bytes = [0; HEAD_BYTES];
        let costs = self.costs;
        let numbers = [VERSION, costs.memory_kib, costs.passes, costs.lanes];
        let numbers = numbers.into_iter().flat_map(u32::to_be_bytes);
        let all = MAGIC.into_iter().chain(numbers).chain(self.salt);
        for (to, from) in bytes.iter_mut().zip(all) {
            *to = from;
        }
        bytes
    }

    fn from_bytes(bytes: &[u8; HEAD_BYTES]) -> Result<Self, OpenError> {
        let rest = bytes.strip_prefix(&MAGIC).ok_or(OpenError::NotAnExport)?;
        let mut numbers = [0; 4];
        let mut rest = rest;
        for number in &mut numbers {
            let (first, after) = rest.split_first_chunk().ok_or(OpenError::NotAnExport)?;
            *number = u32::from_be_bytes(*first);
            rest = after;
        }
        let [version, memory_kib, passes, lanes] = numbers;
        match version {
            VERSION => {}
            0 => return Err(OpenError::NotAnExport),
            _ => return Err(OpenError::Newer),
        }
        let costs = Costs {
            memory_kib,
            passes,
            lanes,
        };
        if !costs.is_usual() {
            return Err(OpenError::Costs);
        }
        let salt = rest.try_into().map_err(|_| OpenError::NotAnExport)?;
        Ok(Self { costs, salt })
    }

    /// `None` when the system does not have the memory, among others.
    fn key(&self, password: &[u8]) -> Option<LessSafeKey> {
        let Costs {
            memory_kib,
            passes,
            lanes,
        } = self.costs;
        let mut key = Zeroizing::new([0; 32]);
        let params = Params::new(memory_kib, passes, lanes, Some(key.len())).ok()?;
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password, &self.salt, key.as_mut())
            .ok()?;
        let key = UnboundKey::new(&AES_256_GCM, key.as_ref()).ok()?;
        Some(LessSafeKey::new(key))
    }
}

/// The key is of this one file, so the nonces need nothing random: seven zeros, the number of the
/// piece and whether it is the last.
fn nonce(index: u32, is_last: bool) -> Nonce {
    let mut nonce = [0; NONCE_LEN];
    let [.., a, b, c, d, last] = &mut nonce;
    [*a, *b, *c, *d] = index.to_be_bytes();
    *last = u8::from(is_last);
    Nonce::assume_unique_for_key(nonce)
}

/// Encrypts the content of one file as it comes.
pub struct Sealer {
    head: [u8; HEAD_BYTES],
    key: LessSafeKey,
    /// What is left of the content for the next piece: never empty once there was any, as nobody knows
    /// yet whether it is the last.
    rest: Vec<u8>,
    /// `None` once there are no more numbers.
    next: Option<u32>,
    head_is_out: bool,
}

impl Sealer {
    /// Makes the key, which takes 64 MiB and a moment.
    pub fn new(password: &str) -> Result<Self, SealError> {
        Self::with(password, COSTS)
    }

    fn with(password: &str, costs: Costs) -> Result<Self, SealError> {
        let mut salt = [0; SALT_BYTES];
        getrandom::fill(&mut salt).map_err(|_| SealError::Random)?;
        let head = Head { costs, salt };
        Ok(Self {
            head: head.to_bytes(),
            key: head.key(password.as_bytes()).ok_or(SealError::Key)?,
            rest: Vec::new(),
            next: Some(0),
            head_is_out: false,
        })
    }

    /// What can go into the file by now.
    pub fn seal(&mut self, content: &[u8]) -> Result<Vec<u8>, SealError> {
        let mut out = self.head();
        self.rest.extend(content);
        // One that is just full may be the last.
        let whole = self.rest.len().saturating_sub(1) / PIECE;
        let rest = self.rest.split_off(whole * PIECE);
        let ready = std::mem::replace(&mut self.rest, rest);
        out.reserve(whole * SEALED);
        for piece in ready.chunks(PIECE) {
            self.piece(piece, false, &mut out)?;
        }
        Ok(out)
    }

    /// The end of the file. Without it the file is not whole.
    pub fn finish(mut self) -> Result<Vec<u8>, SealError> {
        let mut out = self.head();
        let rest = std::mem::take(&mut self.rest);
        self.piece(&rest, true, &mut out)?;
        Ok(out)
    }

    fn head(&mut self) -> Vec<u8> {
        match std::mem::replace(&mut self.head_is_out, true) {
            true => Vec::new(),
            false => self.head.to_vec(),
        }
    }

    fn piece(&mut self, piece: &[u8], is_last: bool, out: &mut Vec<u8>) -> Result<(), SealError> {
        let index = self.next.ok_or(SealError::TooLong)?;
        self.next = index.checked_add(1);
        let mut sealed = piece.to_vec();
        self.key
            .seal_in_place_append_tag(
                nonce(index, is_last),
                Aad::from(&self.head[..]),
                &mut sealed,
            )
            .map_err(|_| SealError::Cipher)?;
        out.extend(sealed);
        Ok(())
    }
}

/// A file whose beginning is that of an export.
pub struct Export<R> {
    head: Head,
    source: R,
}

impl<R: Read> Export<R> {
    /// Reads the beginning, before anybody is asked for a password.
    pub fn read(mut source: R) -> Result<Self, OpenError> {
        let mut bytes = [0; HEAD_BYTES];
        source
            .read_exact(&mut bytes)
            .map_err(|error| match error.kind() {
                io::ErrorKind::UnexpectedEof => OpenError::NotAnExport,
                _ => OpenError::Read(error),
            })?;
        let head = Head::from_bytes(&bytes)?;
        Ok(Self { head, source })
    }

    /// Writes the content. Every piece written is genuine, but only with `Ok` are they all of it: what was
    /// written before an error is not to be used.
    pub fn open(mut self, password: &str, sink: &mut impl Write) -> Result<(), OpenError> {
        let key = self.head.key(password.as_bytes()).ok_or(OpenError::Key)?;
        let head = self.head.to_bytes();
        let mut piece = self.piece()?;
        for index in 0..=u32::MAX {
            let next = match piece.len() {
                SEALED => self.piece()?,
                _ => Vec::new(),
            };
            let is_last = next.is_empty();
            let opened = key
                .open_in_place(nonce(index, is_last), Aad::from(&head[..]), &mut piece)
                .map_err(|_| match index {
                    0 => OpenError::Password,
                    _ => OpenError::Damaged,
                })?;
            sink.write_all(opened).map_err(OpenError::Write)?;
            if is_last {
                return Ok(());
            }
            piece = next;
        }
        Err(OpenError::Damaged)
    }

    /// The next one as it is in the file; shorter only at its end.
    fn piece(&mut self) -> Result<Vec<u8>, OpenError> {
        let mut piece = Vec::with_capacity(SEALED);
        self.source
            .by_ref()
            .take(SEALED as u64)
            .read_to_end(&mut piece)
            .map_err(OpenError::Read)?;
        Ok(piece)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "a good password";
    const CHEAP: Costs = Costs {
        memory_kib: MIN_MEMORY_KIB,
        passes: 1,
        lanes: 1,
    };

    fn content(bytes: usize) -> Vec<u8> {
        (0..bytes)
            .map(|index| (index * 31 + index / 251) as u8)
            .collect()
    }

    /// `step` bytes at a time.
    fn seal(content: &[u8], step: usize) -> Vec<u8> {
        let mut sealer = Sealer::with(PASSWORD, CHEAP).unwrap();
        let mut file = Vec::new();
        for part in content.chunks(step) {
            file.extend(sealer.seal(part).unwrap());
        }
        file.extend(sealer.finish().unwrap());
        file
    }

    fn open(file: &[u8], password: &str) -> Result<Vec<u8>, OpenError> {
        let mut content = Vec::new();
        Export::read(file)?.open(password, &mut content)?;
        Ok(content)
    }

    #[test]
    fn what_went_in_comes_out_whatever_its_length() {
        for (bytes, step) in [
            (0, 1),
            (1, 1),
            (PIECE - 1, 1000),
            (PIECE, PIECE),
            (PIECE + 1, 7000),
            (2 * PIECE, PIECE / 2),
            (3 * PIECE + 5, 5 * PIECE),
        ] {
            let content = content(bytes);
            let file = seal(&content, step);
            let pieces = bytes.div_ceil(PIECE).max(1);
            assert_eq!(file.len(), HEAD_BYTES + bytes + pieces * TAG_BYTES);
            assert_eq!(open(&file, PASSWORD).unwrap(), content, "{bytes}");
        }
        assert_ne!(seal(b"same", 4), seal(b"same", 4));
    }

    /// The example of `docs/export-format.md`, so that a file of today can be opened later.
    #[test]
    fn a_file_of_the_first_version_opens() {
        let file = concat!(
            "48424558504f52540000000100004c00000000010000000130313233343536373839616263646566",
            "719a0bc931f7361fef52c65aa1ddac906eadcc3babdf84"
        );
        let file: Vec<u8> = (0..file.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&file[at..at + 2], 16).unwrap())
            .collect();
        assert_eq!(open(&file, PASSWORD).unwrap(), b"content");
    }

    #[test]
    fn the_real_costs_are_among_those_that_are_opened() {
        assert!(COSTS.is_usual());
        let file = Sealer::new(PASSWORD).unwrap().finish().unwrap();
        assert_eq!(open(&file, PASSWORD).unwrap(), b"");
    }

    #[test]
    fn another_password_opens_nothing() {
        let file = seal(b"content", 7);
        for wrong in ["", "a good passwor", "A good password", "a good password "] {
            assert!(matches!(open(&file, wrong), Err(OpenError::Password)));
        }
    }

    #[test]
    fn every_damage_is_seen() {
        let content = content(3 * PIECE + 100);
        let file = seal(&content, PIECE);
        let at = |piece: usize| HEAD_BYTES + piece * SEALED;
        assert_eq!(open(&file, PASSWORD).unwrap(), content);

        // One bit anywhere: the head, the content, a tag and the last byte.
        for place in [
            0,
            8,
            11,
            12,
            15,
            19,
            23,
            24,
            39,
            40,
            at(1) - 1,
            at(1),
            at(2) + 9,
            at(3),
            file.len() - 1,
        ] {
            let mut bent = file.clone();
            bent[place] ^= 1;
            assert!(open(&bent, PASSWORD).is_err(), "{place}");
        }
        // Cut off, also right behind a piece.
        for end in [
            0,
            7,
            HEAD_BYTES,
            at(1),
            at(2),
            at(3),
            at(3) + 16,
            file.len() - 1,
        ] {
            assert!(open(&file[..end], PASSWORD).is_err(), "{end}");
        }
        // Something behind it, also a piece that is genuine.
        for more in [&[0][..], &file[at(3)..], &file[at(0)..at(1)], &file[..]] {
            let longer = [&file[..], more].concat();
            assert!(open(&longer, PASSWORD).is_err());
        }
        let pieces: Vec<&[u8]> = (0..4)
            .map(|piece| &file[at(piece)..at(piece + 1).min(file.len())])
            .collect();
        for order in [
            &[1, 0, 2, 3][..],
            &[0, 2, 1, 3],
            &[0, 2, 3],
            &[0, 1, 1, 2, 3],
            &[3],
            &[0, 3],
        ] {
            let mut other = file[..HEAD_BYTES].to_vec();
            for piece in order {
                other.extend(pieces[*piece]);
            }
            assert!(open(&other, PASSWORD).is_err(), "{order:?}");
        }
        // A piece or the head of another file with the same password.
        let second = seal(&content, PIECE);
        let mixed = [&file[..at(1)], &second[at(1)..]].concat();
        assert!(matches!(open(&mixed, PASSWORD), Err(OpenError::Damaged)));
        let mixed = [&second[..HEAD_BYTES], &file[HEAD_BYTES..]].concat();
        assert!(matches!(open(&mixed, PASSWORD), Err(OpenError::Password)));
    }

    #[test]
    fn what_a_file_asks_for_has_limits() {
        let file = seal(b"content", 7);
        let ask = |place: usize, number: u32| {
            let mut bent = file.clone();
            bent[place..place + 4].copy_from_slice(&number.to_be_bytes());
            open(&bent, PASSWORD).unwrap_err()
        };
        assert!(matches!(ask(8, 0), OpenError::NotAnExport));
        assert!(matches!(ask(8, 2), OpenError::Newer));
        for (place, number) in [
            (12, 0),
            (12, MIN_MEMORY_KIB - 1),
            (12, MAX_MEMORY_KIB + 1),
            (12, u32::MAX),
            (16, 0),
            (16, MAX_PASSES + 1),
            (20, 0),
            (20, MAX_LANES + 1),
        ] {
            assert!(
                matches!(ask(place, number), OpenError::Costs),
                "{place} {number}"
            );
        }
        assert!(matches!(
            open(b"PK\x03\x04", ""),
            Err(OpenError::NotAnExport)
        ));
        assert!(matches!(
            open(&[b'x'; 100], ""),
            Err(OpenError::NotAnExport)
        ));
    }

    #[test]
    fn a_disk_that_is_full_is_no_damage() {
        let file = seal(b"content", 7);
        let export = Export::read(&file[..]).unwrap();
        let refused = export.open(PASSWORD, &mut &mut [0; 3][..]);
        assert!(matches!(refused, Err(OpenError::Write(_))));
    }
}
