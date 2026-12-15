//! What the agent keeps between starts: the server's address and certificate fingerprint, its own
//! device id and token. One JSON file in the agent's folder.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use hangar_backup_protocol::agent::{DeviceToken, Platform};
use hangar_backup_protocol::{validate_address, ChunkId, Fingerprint};
use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "access.json";
pub const DIR_VARIABLE: &str = "HANGAR_BACKUP_AGENT_DIR";

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
    #[error("this device is not connected to a server yet")]
    Missing,
    #[error("the access file is damaged")]
    Damaged,
    #[error("the access file cannot be read or written: {0}")]
    Io(#[from] io::Error),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    pub address: String,
    pub fingerprint: Option<Fingerprint>,
    pub device_id: i64,
    pub token: DeviceToken,
}

/// Hides the token.
impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Access({}, device {})", self.address, self.device_id)
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    address: String,
    fingerprint: Option<String>,
    device_id: i64,
    token: String,
}

impl Access {
    pub fn exists(dir: &Path) -> bool {
        dir.join(FILE_NAME).exists()
    }

    /// Tells what the agent noted with this access from what it noted with an earlier one: every
    /// server counts its jobs from 1. Nothing of the token can be learned from it.
    pub fn origin(&self) -> String {
        let mut origin = ChunkId::of(self.token.0.as_bytes()).to_string();
        origin.truncate(16);
        origin
    }

    pub fn load(dir: &Path) -> Result<Self, AccessError> {
        let text = match fs::read(dir.join(FILE_NAME)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(AccessError::Missing)
            }
            Err(error) => return Err(error.into()),
        };
        let stored: Stored = serde_json::from_slice(&text).map_err(|_| AccessError::Damaged)?;
        let fingerprint = match stored.fingerprint {
            Some(text) => Some(
                text.parse::<Fingerprint>()
                    .map_err(|_| AccessError::Damaged)?,
            ),
            None => None,
        };
        if validate_address(&stored.address).is_err() || stored.token.is_empty() {
            return Err(AccessError::Damaged);
        }
        Ok(Self {
            address: stored.address,
            fingerprint,
            device_id: stored.device_id,
            token: DeviceToken(stored.token),
        })
    }

    /// Complete or not there: written to a temporary file, synced, then renamed over the old one.
    pub fn save(&self, dir: &Path) -> Result<(), AccessError> {
        let stored = Stored {
            address: self.address.clone(),
            fingerprint: self.fingerprint.map(|fingerprint| fingerprint.to_string()),
            device_id: self.device_id,
            token: self.token.0.clone(),
        };
        let text = serde_json::to_vec_pretty(&stored).map_err(|_| AccessError::Damaged)?;
        fs::create_dir_all(dir)?;
        let temporary = dir.join(format!("{FILE_NAME}.tmp"));
        // A file left by a crash may have other permissions; the new one starts private.
        let _ = fs::remove_file(&temporary);
        let written = write_private(&temporary, &text)
            .and_then(|()| fs::rename(&temporary, dir.join(FILE_NAME)));
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        #[cfg(unix)]
        if let Ok(folder) = fs::File::open(dir) {
            let _ = folder.sync_all();
        }
        Ok(())
    }
}

/// Writes a new file only this user may read.
pub fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// The agent's folder: `HANGAR_BACKUP_AGENT_DIR`, else the place the platform keeps state.
pub fn default_dir(platform: Platform, var: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| {
        var(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = set(DIR_VARIABLE) {
        return Some(dir);
    }
    match platform {
        Platform::Windows => set("LOCALAPPDATA").map(|base| base.join("Hangar Backup Agent")),
        Platform::Macos => {
            set("HOME").map(|home| home.join("Library/Application Support/Hangar Backup Agent"))
        }
        Platform::Linux => set("XDG_STATE_HOME")
            .filter(|base| base.is_absolute())
            .or_else(|| set("HOME").map(|home| home.join(".local/state")))
            .map(|base| base.join("hangar-backup-agent")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn access() -> Access {
        Access {
            address: "https://nas.local:8480".into(),
            fingerprint: Some(Fingerprint([0xab; 32])),
            device_id: 7,
            token: DeviceToken("tok-secret".into()),
        }
    }

    #[test]
    fn access_comes_back_and_stays_out_of_debug() {
        let dir = TempDir::new("access-roundtrip");
        assert!(matches!(
            Access::load(dir.path()),
            Err(AccessError::Missing)
        ));
        access().save(dir.path()).unwrap();
        assert!(Access::exists(dir.path()));
        assert_eq!(Access::load(dir.path()).unwrap(), access());
        assert!(!format!("{:?}", access()).contains("tok-secret"));
        let plain = Access {
            fingerprint: None,
            ..access()
        };
        plain.save(dir.path()).unwrap();
        assert_eq!(Access::load(dir.path()).unwrap(), plain);
        let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn a_damaged_file_is_named_so() {
        let dir = TempDir::new("access-damaged");
        for text in [
            "not json",
            r#"{"address":"ftp://x","fingerprint":null,"device_id":1,"token":"t"}"#,
            r#"{"address":"https://a","fingerprint":"zz","device_id":1,"token":"t"}"#,
            r#"{"address":"https://a","fingerprint":null,"device_id":1,"token":""}"#,
        ] {
            fs::write(dir.path().join(FILE_NAME), text).unwrap();
            assert!(
                matches!(Access::load(dir.path()), Err(AccessError::Damaged)),
                "{text}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("access-mode");
        access().save(dir.path()).unwrap();
        let mode = fs::metadata(dir.path().join(FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    const STATE: &str = if cfg!(windows) { "C:\\state" } else { "/state" };

    #[test]
    fn the_folder_follows_the_platform() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        let own = env(&[(DIR_VARIABLE, "/custom"), ("HOME", "/home/me")]);
        let (home, state) = (PathBuf::from("/home/me"), PathBuf::from(STATE));
        assert_eq!(
            default_dir(Platform::Linux, &own),
            Some(PathBuf::from("/custom"))
        );
        let linux = env(&[("HOME", "/home/me")]);
        assert_eq!(
            default_dir(Platform::Linux, &linux),
            Some(home.join(".local/state").join("hangar-backup-agent"))
        );
        let xdg = env(&[("XDG_STATE_HOME", STATE), ("HOME", "/home/me")]);
        assert_eq!(
            default_dir(Platform::Linux, &xdg),
            Some(state.join("hangar-backup-agent"))
        );
        let mac = env(&[("HOME", "/Users/me")]);
        assert_eq!(
            default_dir(Platform::Macos, &mac),
            Some(
                PathBuf::from("/Users/me").join("Library/Application Support/Hangar Backup Agent")
            )
        );
        let windows = env(&[("LOCALAPPDATA", "C:\\Users\\me\\AppData\\Local")]);
        assert_eq!(
            default_dir(Platform::Windows, &windows),
            Some(PathBuf::from("C:\\Users\\me\\AppData\\Local").join("Hangar Backup Agent"))
        );
        assert_eq!(default_dir(Platform::Linux, &env(&[])), None);
    }
}
