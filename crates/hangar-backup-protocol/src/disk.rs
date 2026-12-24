//! Whole disks: which disk is meant, what a computer says about its disks, the boot stick that
//! writes one back without the installed system, and single files read out of the image of one
//! (ADR 0005). Types and checks only.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::image::{validate_image_path, IMAGE_BLOCK_BYTES, MAX_IMAGE_BLOCKS};
use crate::{is_invisible, Fingerprint, Reason};

/// The serial number of a disk and the name of its model.
pub const MAX_DISK_TEXT_CHARS: usize = 200;
/// Disks in one [`DiskList`].
pub const MAX_DISKS: usize = 64;
/// Partitions of one disk in a list, and in [`ImagePartitions`].
pub const MAX_DISK_PARTITIONS: usize = 128;
/// Mount points of one partition.
pub const MAX_DISK_MOUNTS: usize = 32;
/// Entries of one answer of [`ImageEntries`].
pub const MAX_IMAGE_ENTRIES: usize = 1000;
/// The largest disk an image holds.
pub const MAX_DISK_BYTES: u64 = MAX_IMAGE_BLOCKS * IMAGE_BLOCK_BYTES as u64;

/// The admin chooses a disk by these texts, so nothing in them may be hidden.
fn is_text(text: &str, most: usize) -> bool {
    text.chars().count() <= most && !text.chars().any(is_invisible)
}

/// What a system says about a disk in the form that is allowed here. Whoever makes a [`DiskList`]
/// sends every text through this, as one that is refused takes the whole list with it.
pub fn clean_disk_text(text: &str) -> String {
    let text: String = text.chars().filter(|c| !is_invisible(*c)).collect();
    let text: String = text.trim().chars().take(MAX_DISK_TEXT_CHARS).collect();
    text.trim_end().to_owned()
}

/// What a disk is recognized by, also after its path changed with a reboot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskId {
    pub serial: String,
    pub bytes: u64,
}

impl DiskId {
    /// A disk without a serial number cannot be told from another of its size.
    pub fn is_valid(&self) -> bool {
        !self.serial.trim().is_empty()
            && is_text(&self.serial, MAX_DISK_TEXT_CHARS)
            && (1..=MAX_DISK_BYTES).contains(&self.bytes)
    }
}

/// Why a disk cannot be backed up or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskRefusal {
    /// No serial number, or another disk with the same one and size.
    NoIdentity,
    InUse,
    /// Holds the running system.
    System,
    ReadOnly,
    Unsupported,
    EncryptedLocked,
    NoRights,
    PartitionTable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskPartition {
    /// As the table counts them, from 1; logical partitions of an MBR from 5.
    pub number: u32,
    pub offset: u64,
    pub bytes: u64,
    pub file_system: Option<String>,
    /// Drive letters or mount points.
    pub mounts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    /// Where the disk is now, in the form of [`validate_image_path`].
    pub path: String,
    pub model: String,
    pub id: DiskId,
    pub sector: u32,
    pub removable: bool,
    pub system: bool,
    pub partitions: Vec<DiskPartition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_backup: Option<DiskRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_restore: Option<DiskRefusal>,
}

impl DiskInfo {
    /// Whether what a computer says about a disk stays within the limits. A disk without a usable
    /// identity is listed, but only as one that is refused both ways.
    pub fn is_valid(&self) -> bool {
        let identified = self.id.is_valid()
            || (self.no_backup.is_some()
                && self.no_restore.is_some()
                && is_text(&self.id.serial, MAX_DISK_TEXT_CHARS));
        identified
            && validate_image_path(&self.path)
            && !self.path.chars().any(is_invisible)
            && is_text(&self.model, MAX_DISK_TEXT_CHARS)
            && matches!(self.sector, 512 | 4096)
            && self.partitions.len() <= MAX_DISK_PARTITIONS
            && self.partitions.iter().all(|partition| {
                partition
                    .file_system
                    .as_deref()
                    .is_none_or(|name| is_text(name, MAX_DISK_TEXT_CHARS))
                    && partition.mounts.len() <= MAX_DISK_MOUNTS
                    && partition
                        .mounts
                        .iter()
                        .all(|mount| is_text(mount, crate::MAX_PATH_BYTES))
            })
    }
}

/// Answer to `POST /api/v1/devices/{id}/disks`, asked of the computer while somebody waits.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskList {
    pub disks: Vec<DiskInfo>,
}

impl DiskList {
    /// Disks with one identity cannot be told apart, so each of them has to be refused both ways.
    pub fn is_valid(&self) -> bool {
        let is_refused = |disk: &DiskInfo| disk.no_backup.is_some() && disk.no_restore.is_some();
        let has_twin = |disk: &DiskInfo| {
            let same = self.disks.iter().filter(|other| other.id == disk.id);
            same.count() > 1
        };
        self.disks.len() <= MAX_DISKS
            && self.disks.iter().all(DiskInfo::is_valid)
            && self
                .disks
                .iter()
                .all(|disk| is_refused(disk) || !has_twin(disk))
    }
}

/// The one disk with this identity; `None` when there is none, or more than one.
pub fn find_disk<'a>(disks: &'a [DiskInfo], id: &DiskId) -> Option<&'a DiskInfo> {
    if !id.is_valid() {
        return None;
    }
    let mut same = disks.iter().filter(|disk| disk.id == *id);
    same.next().filter(|_| same.next().is_none())
}

// ---- Boot stick -------------------------------------------------------------------------------

/// How long a rescue code can be used, once.
pub const RESCUE_CODE_MS: i64 = 60 * 60 * 1000;
/// How long the session it opens lasts, counted from the last read of image data.
pub const RESCUE_SESSION_MS: i64 = 24 * 60 * 60 * 1000;
/// However much is read, a session ends this long after the code was taken.
pub const RESCUE_SESSION_MAX_MS: i64 = 7 * RESCUE_SESSION_MS;
/// Characters of a code without its dashes.
pub const RESCUE_CODE_CHARS: usize = 32;
/// Half of the code is the secret, half the start of the certificate's fingerprint.
pub const RESCUE_HALF_BYTES: usize = 10;

/// Crockford's Base32: no I, L, O and U.
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RescueCodeError {
    #[error("a rescue code has 32 characters")]
    Length,
    #[error("a rescue code has digits and letters only, and no U")]
    Character,
}

/// What a rescue code holds.
#[derive(Clone, PartialEq, Eq)]
pub struct RescueKey {
    pub secret: [u8; RESCUE_HALF_BYTES],
    /// The start of the fingerprint of the server's certificate. `None` for a server behind a
    /// public certificate: then only the system's certificates count.
    pub fingerprint: Option<[u8; RESCUE_HALF_BYTES]>,
}

/// Hides the secret.
impl fmt::Debug for RescueKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RescueKey(hidden)")
    }
}

impl RescueKey {
    /// `secret` has to be 80 fresh random bits.
    pub fn new(secret: [u8; RESCUE_HALF_BYTES], fingerprint: Option<&Fingerprint>) -> Self {
        let fingerprint = fingerprint.map(|full| {
            let mut start = [0; RESCUE_HALF_BYTES];
            start.copy_from_slice(&full.0[..RESCUE_HALF_BYTES]);
            start
        });
        Self {
            secret,
            fingerprint,
        }
    }

    /// Whether the certificate is the one the code names. A code without a fingerprint names none.
    pub fn names(&self, certificate: &Fingerprint) -> bool {
        self.fingerprint
            .is_some_and(|start| certificate.0.starts_with(&start))
    }

    /// The code as it is shown: 8 groups of 4, also the spelling to hash on the server.
    pub fn code(&self) -> String {
        let mut bytes = [0u8; 2 * RESCUE_HALF_BYTES];
        bytes[..RESCUE_HALF_BYTES].copy_from_slice(&self.secret);
        if let Some(start) = self.fingerprint {
            bytes[RESCUE_HALF_BYTES..].copy_from_slice(&start);
        }
        let mut text = String::with_capacity(RESCUE_CODE_CHARS + 7);
        // Five bytes are eight characters.
        for (group, five) in bytes.chunks(5).enumerate() {
            let value = five
                .iter()
                .fold(0u64, |value, byte| value << 8 | u64::from(*byte));
            for place in 0..8 {
                if (group * 8 + place) % 4 == 0 && group + place > 0 {
                    text.push('-');
                }
                text.push(char::from(
                    CROCKFORD[(value >> (35 - 5 * place)) as usize & 31],
                ));
            }
        }
        text
    }

    /// Reads a code as somebody typed it: any case, dashes and spaces anywhere, O for 0, I and L
    /// for 1.
    pub fn read(typed: &str) -> Result<Self, RescueCodeError> {
        let mut bytes = [0u8; 2 * RESCUE_HALF_BYTES];
        let (mut count, mut value, mut bits, mut at) = (0, 0u64, 0, 0);
        for character in typed.chars().filter(|c| *c != '-' && !c.is_whitespace()) {
            let character = match character.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            };
            let digit = CROCKFORD
                .iter()
                .position(|known| char::from(*known) == character)
                .ok_or(RescueCodeError::Character)?;
            count += 1;
            if count > RESCUE_CODE_CHARS {
                return Err(RescueCodeError::Length);
            }
            value = (value << 5 | digit as u64) & 0xFFFF;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes[at] = (value >> bits) as u8;
                at += 1;
            }
        }
        if count != RESCUE_CODE_CHARS {
            return Err(RescueCodeError::Length);
        }
        let (mut secret, mut start) = ([0; RESCUE_HALF_BYTES], [0; RESCUE_HALF_BYTES]);
        secret.copy_from_slice(&bytes[..RESCUE_HALF_BYTES]);
        start.copy_from_slice(&bytes[RESCUE_HALF_BYTES..]);
        Ok(Self {
            secret,
            fingerprint: (start != [0; RESCUE_HALF_BYTES]).then_some(start),
        })
    }
}

/// `POST /api/v1/devices/{id}/rescue`, asked with the password and, while it is on, the second
/// factor. Without `Debug`, for the password.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RescueCodeRequest {
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// Its answer. Without `Debug`, for the code.
#[derive(Clone, Serialize, Deserialize)]
pub struct RescueCode {
    pub code: String,
    pub expires_ms: i64,
}

/// `POST /api/v1/rescue/session`, the only route of the stick without a token. Without `Debug`.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RescueSessionRequest {
    pub code: String,
}

/// The credential of a stick: reading only, the images of one computer. `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RescueToken(pub String);

impl fmt::Debug for RescueToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RescueToken(hidden)")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RescueSession {
    pub token: RescueToken,
    pub expires_ms: i64,
    pub device_name: String,
}

/// One image a stick may write back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RescueImage {
    pub snapshot_id: i64,
    pub job_name: String,
    pub snapshot_at: i64,
    /// The size of the image.
    pub bytes: u64,
    /// The disk it is of; `None` for the image of a file or of a source named by its path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskId>,
    /// The sector size a disk needs; `None` when the image does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sector: Option<u32>,
}

/// `GET /api/v1/rescue/images`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RescueImages {
    pub images: Vec<RescueImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum RescueOutcome {
    /// Written and every block checked.
    Restored { bytes: u64 },
    Failed {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Reason>,
    },
}

/// `POST /api/v1/rescue/images/{snapshot}/result`, for the history of restores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RescueResult {
    /// The disk that was written.
    pub disk: DiskId,
    pub outcome: RescueOutcome,
}

// ---- Files out of an image --------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePartition {
    pub number: u32,
    pub bytes: u64,
    pub file_system: Option<String>,
    pub label: Option<String>,
    /// Whether its folders and files can be listed.
    pub readable: bool,
}

/// `GET /api/v1/snapshots/{id}/image/partitions`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePartitions {
    pub partitions: Vec<ImagePartition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageEntryKind {
    Folder,
    File,
    /// A symbolic link, junction or other reparse point. Never followed.
    Link,
    Other,
}

/// Why an entry cannot be read. It is named so and never delivered as an empty file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageUnreadable {
    Compressed,
    Encrypted,
    Link,
    Damaged,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEntry {
    pub name: String,
    pub kind: ImageEntryKind,
    /// Of a file, in bytes.
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<ImageUnreadable>,
}

/// `GET /api/v1/snapshots/{id}/image/entries?partition=&path=&cursor=`: folders first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEntries {
    /// At most [`MAX_IMAGE_ENTRIES`].
    pub entries: Vec<ImageEntry>,
    /// Set when there is more: the next question names it as `cursor`.
    pub next: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(serial: &str) -> DiskId {
        DiskId {
            serial: serial.into(),
            bytes: 1 << 30,
        }
    }

    fn disk(serial: &str) -> DiskInfo {
        DiskInfo {
            path: "/dev/sdb".into(),
            model: "Disk".into(),
            id: id(serial),
            sector: 512,
            removable: false,
            system: false,
            partitions: Vec::new(),
            no_backup: None,
            no_restore: None,
        }
    }

    #[test]
    fn a_disk_needs_a_serial_number_and_a_size() {
        assert!(id("S123").is_valid());
        for serial in ["", "   ", "a\nb", &"x".repeat(MAX_DISK_TEXT_CHARS + 1)] {
            assert!(!id(serial).is_valid(), "{serial:?}");
        }
        for bytes in [0, MAX_DISK_BYTES + 1] {
            assert!(!DiskId { bytes, ..id("S") }.is_valid());
        }
    }

    #[test]
    fn a_disk_without_identity_is_listed_only_as_refused() {
        let mut none = disk("");
        assert!(!none.is_valid());
        none.no_backup = Some(DiskRefusal::NoIdentity);
        none.no_restore = Some(DiskRefusal::NoIdentity);
        assert!(none.is_valid());
        let mut odd = disk("S");
        odd.sector = 520;
        assert!(!odd.is_valid());
        let list = DiskList {
            disks: vec![disk("S"); MAX_DISKS + 1],
        };
        assert!(!list.is_valid());
    }

    #[test]
    fn two_disks_with_one_identity_are_not_chosen() {
        let disks = [disk("A"), disk("B"), disk("B")];
        assert_eq!(find_disk(&disks, &id("A")), Some(&disks[0]));
        assert_eq!(find_disk(&disks, &id("B")), None);
        assert_eq!(find_disk(&disks, &id("C")), None);
        assert_eq!(find_disk(&disks, &id("")), None);
    }

    #[test]
    fn disks_with_one_identity_are_listed_only_as_refused() {
        let refused = |serial: &str| DiskInfo {
            no_backup: Some(DiskRefusal::NoIdentity),
            no_restore: Some(DiskRefusal::NoIdentity),
            ..disk(serial)
        };
        let is_valid = |disks: Vec<DiskInfo>| DiskList { disks }.is_valid();
        assert!(is_valid(vec![disk("A"), disk("B")]));
        assert!(!is_valid(vec![disk("A"), disk("A")]));
        assert!(!is_valid(vec![refused("A"), disk("A")]));
        let mut half = refused("A");
        half.no_backup = None;
        assert!(!is_valid(vec![refused("A"), half]));
        assert!(is_valid(vec![refused("A"), refused("A"), disk("B")]));
        assert!(is_valid(vec![refused(""), refused("")]));
    }

    #[test]
    fn no_text_of_a_disk_hides_anything_and_cleaning_makes_it_fit() {
        for sign in [
            '\n', '\u{200B}', '\u{200E}', '\u{200F}', '\u{2028}', '\u{202A}', '\u{202E}',
            '\u{2066}', '\u{2069}', '\u{FEFF}', '\u{AD}', '\u{61C}',
        ] {
            let text = format!(" Fast{sign} disk ");
            let changes: [fn(&mut DiskInfo, String); 5] = [
                |disk, text| disk.model = text,
                |disk, text| disk.id.serial = text,
                |disk, text| disk.path = format!("/dev/{text}"),
                |disk, text| disk.partitions[0].file_system = Some(text),
                |disk, text| disk.partitions[0].mounts = vec![text],
            ];
            for (index, change) in changes.into_iter().enumerate() {
                let with = |text: &str| {
                    let mut disk = disk("S");
                    disk.partitions.push(DiskPartition {
                        number: 1,
                        offset: 0,
                        bytes: 1,
                        file_system: None,
                        mounts: Vec::new(),
                    });
                    change(&mut disk, text.to_owned());
                    disk.is_valid()
                };
                assert!(!with(&text), "{index} {sign:?}");
                assert!(with(&clean_disk_text(&text)), "{index} {sign:?}");
            }
            assert_eq!(clean_disk_text(&text), "Fast disk");
        }
        let long = format!("{} x", "\u{e4}".repeat(MAX_DISK_TEXT_CHARS - 1));
        assert_eq!(
            clean_disk_text(&long).chars().count(),
            MAX_DISK_TEXT_CHARS - 1
        );
        assert_eq!(clean_disk_text("Größe 5\u{a0}TB"), "Größe 5\u{a0}TB");
    }

    #[test]
    fn a_refusal_is_snake_case_on_the_wire() {
        assert_eq!(
            serde_json::to_value(DiskRefusal::EncryptedLocked).unwrap(),
            "encrypted_locked"
        );
    }

    #[test]
    fn a_rescue_code_is_read_back_and_forgives_typing() {
        let certificate = Fingerprint([0xA7; 32]);
        let key = RescueKey::new([0, 1, 2, 3, 4, 250, 251, 252, 253, 254], Some(&certificate));
        let code = key.code();
        assert_eq!(code.len(), RESCUE_CODE_CHARS + 7);
        assert!(code.split('-').all(|group| group.len() == 4), "{code}");
        assert_eq!(RescueKey::read(&code), Ok(key.clone()));
        let typed = code
            .replace('-', " ")
            .replace('0', "o")
            .replace('1', "l")
            .to_lowercase();
        assert_eq!(RescueKey::read(&typed), Ok(key.clone()));
        assert_eq!(RescueKey::read(&code.replace('1', "I")), Ok(key.clone()));
        assert!(key.names(&certificate));
        assert!(!key.names(&Fingerprint([0xA8; 32])));
        assert!(!format!("{key:?}").contains("250"));
    }

    #[test]
    fn a_rescue_code_has_the_bits_in_order() {
        let key = RescueKey::new([0xFF; 10], None);
        assert_eq!(key.code(), "ZZZZ-ZZZZ-ZZZZ-ZZZZ-0000-0000-0000-0000");
        let read = RescueKey::read(&key.code()).unwrap();
        assert_eq!(read.fingerprint, None);
        assert!(!read.names(&Fingerprint([0; 32])));
    }

    #[test]
    fn what_is_no_rescue_code_is_refused() {
        let good = RescueKey::new([7; 10], None).code();
        assert_eq!(RescueKey::read(""), Err(RescueCodeError::Length));
        assert_eq!(RescueKey::read(&good[1..]), Err(RescueCodeError::Length));
        assert_eq!(
            RescueKey::read(&format!("{good}0")),
            Err(RescueCodeError::Length)
        );
        for wrong in ["U", "*", "ä"] {
            let code = format!("{wrong}{}", &good[1..]);
            assert_eq!(RescueKey::read(&code), Err(RescueCodeError::Character));
        }
    }
}
