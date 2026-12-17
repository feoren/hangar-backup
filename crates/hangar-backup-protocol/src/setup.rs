//! Adding a computer in one step (ADR 0004): the programs the server hands out, and the invite
//! appended to the Windows agent (the tag).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::agent::Platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}

/// A system and a processor the agent is built for, written `windows-x86_64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub platform: Platform,
    pub arch: Arch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("no system the agent is built for")]
pub struct TargetError;

impl Target {
    pub const ALL: [Self; 6] = [
        Self::new(Platform::Windows, Arch::X86_64),
        Self::new(Platform::Windows, Arch::Aarch64),
        Self::new(Platform::Linux, Arch::X86_64),
        Self::new(Platform::Linux, Arch::Aarch64),
        Self::new(Platform::Macos, Arch::X86_64),
        Self::new(Platform::Macos, Arch::Aarch64),
    ];

    pub const fn new(platform: Platform, arch: Arch) -> Self {
        Self { platform, arch }
    }

    /// The one this program was built for, if it is one of [`Self::ALL`].
    pub fn this() -> Option<Self> {
        let platform = match std::env::consts::OS {
            "windows" => Platform::Windows,
            "linux" => Platform::Linux,
            "macos" => Platform::Macos,
            _ => return None,
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => Arch::X86_64,
            "aarch64" => Arch::Aarch64,
            _ => return None,
        };
        Some(Self::new(platform, arch))
    }

    fn file(self, program: &str) -> String {
        let extension = match self.platform {
            Platform::Windows => ".exe",
            Platform::Linux | Platform::Macos => "",
        };
        format!("hangar-backup-{program}-{self}{extension}")
    }

    /// `hangar-backup-agent-windows-x86_64.exe`
    pub fn agent_file(self) -> String {
        self.file("agent")
    }

    /// The icon beside the clock; Linux has none.
    pub fn tray_file(self) -> Option<String> {
        match self.platform {
            Platform::Linux => None,
            Platform::Windows | Platform::Macos => Some(self.file("tray")),
        }
    }

    /// Whether a file name is one the server may hand out, and for which target.
    pub fn of_file(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|target| {
            target.agent_file() == name || target.tray_file().as_deref() == Some(name)
        })
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let platform = match self.platform {
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Macos => "macos",
        };
        let arch = match self.arch {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "aarch64",
        };
        write!(f, "{platform}-{arch}")
    }
}

impl FromStr for Target {
    type Err = TargetError;

    fn from_str(text: &str) -> Result<Self, TargetError> {
        Self::ALL
            .into_iter()
            .find(|target| target.to_string() == text)
            .ok_or(TargetError)
    }
}

impl Serialize for Target {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Ends every tag. The number counts up when its form changes.
pub const TAG_MARK: &[u8] = b"HANGAR-BACKUP-INVITE-1";

/// An invite is far shorter; more is no tag.
pub const MAX_TAG_INVITE_BYTES: usize = 1024;

/// What the server appends to the agent: the invite, its length as 4 bytes little endian, the mark.
pub fn tag(invite: &str) -> Option<Vec<u8>> {
    let length = u32::try_from(invite.len()).ok()?;
    if invite.len() > MAX_TAG_INVITE_BYTES {
        return None;
    }
    let mut tag = Vec::with_capacity(invite.len() + 4 + TAG_MARK.len());
    tag.extend_from_slice(invite.as_bytes());
    tag.extend_from_slice(&length.to_le_bytes());
    tag.extend_from_slice(TAG_MARK);
    Some(tag)
}

/// The tag at the end of a program: the invite and how many bytes the tag takes. `end` holds at
/// least the last [`max_tag_bytes`] bytes of the file, or all of it.
pub fn read_tag(end: &[u8]) -> Option<(String, usize)> {
    let rest = end.strip_suffix(TAG_MARK)?;
    let split = rest.len().checked_sub(4)?;
    let (rest, length) = rest.split_at(split);
    let length = usize::try_from(u32::from_le_bytes(length.try_into().ok()?)).ok()?;
    if length > MAX_TAG_INVITE_BYTES {
        return None;
    }
    let start = rest.len().checked_sub(length)?;
    let invite = std::str::from_utf8(&rest[start..]).ok()?;
    Some((invite.to_owned(), length + 4 + TAG_MARK.len()))
}

/// How many bytes at the end of a file [`read_tag`] needs at most.
pub const fn max_tag_bytes() -> usize {
    MAX_TAG_INVITE_BYTES + 4 + TAG_MARK.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_found_behind_the_program() {
        let invite = "https://nas.local:8480/invite#abc.0123";
        let mut file = b"MZ program bytes".to_vec();
        let length = file.len();
        file.extend(tag(invite).unwrap());
        let (found, size) = read_tag(&file).unwrap();
        assert_eq!(found, invite);
        assert_eq!(file.len() - size, length);
    }

    #[test]
    fn no_tag_is_no_tag() {
        assert_eq!(read_tag(b"MZ program bytes"), None);
        assert_eq!(read_tag(TAG_MARK), None);
        // The length claims more than there is.
        let mut file = 99u32.to_le_bytes().to_vec();
        file.extend_from_slice(TAG_MARK);
        assert_eq!(read_tag(&file), None);
        let mut long = vec![b'a'; MAX_TAG_INVITE_BYTES + 1];
        long.extend_from_slice(
            &u32::try_from(MAX_TAG_INVITE_BYTES + 1)
                .unwrap()
                .to_le_bytes(),
        );
        long.extend_from_slice(TAG_MARK);
        assert_eq!(read_tag(&long), None);
        assert_eq!(tag(&"a".repeat(MAX_TAG_INVITE_BYTES + 1)), None);
    }

    #[test]
    fn targets_have_their_names_and_files() {
        for target in Target::ALL {
            assert_eq!(target.to_string().parse::<Target>(), Ok(target));
            assert_eq!(Target::of_file(&target.agent_file()), Some(target));
        }
        let windows: Target = "windows-x86_64".parse().unwrap();
        assert_eq!(
            windows.agent_file(),
            "hangar-backup-agent-windows-x86_64.exe"
        );
        assert_eq!(
            windows.tray_file().as_deref(),
            Some("hangar-backup-tray-windows-x86_64.exe")
        );
        let linux: Target = "linux-aarch64".parse().unwrap();
        assert_eq!(linux.agent_file(), "hangar-backup-agent-linux-aarch64");
        assert_eq!(linux.tray_file(), None);
        for name in [
            "../etc/passwd",
            "hangar-backup-tray-linux-x86_64",
            "",
            "hangar-backup-agent-windows-x86_64",
        ] {
            assert_eq!(Target::of_file(name), None, "{name}");
        }
        assert!("windows-arm".parse::<Target>().is_err());
    }
}
