//! The agent programs the server hands out, and the Windows agent with an invite appended
//! (ADR 0004). Only the names of [`Target`] are looked up, never a path from a client. A release has
//! `<name>.sig` beside each program, by which an agent can replace itself.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use hangar_backup_protocol::agent::Platform;
use hangar_backup_protocol::ease::{SignedProgram, MAX_PROGRAM_BYTES};
use hangar_backup_protocol::{tag, Invite, Target};
use sha2::{Digest as _, Sha256};

/// What follows the name of a program in that of its signature.
const SIGNATURE: &str = ".sig";
const MAX_SIGNATURE_BYTES: u64 = 4096;

#[derive(Debug, thiserror::Error)]
pub enum AgentsError {
    /// Also for a name that is none of ours, a link or a folder: the client learns nothing more.
    #[error("there is no such program")]
    Missing,
    #[error("a installer is only made for Windows")]
    NotWindows,
    /// Never says what was sent: it is an invite.
    #[error("this is not an invite")]
    Invite,
    #[error("reading a program: {0}")]
    Io(#[from] io::Error),
}

/// An open program and what follows it.
pub struct Program {
    pub file: File,
    /// Bytes of the file that are sent; it may not grow meanwhile.
    pub len: u64,
    /// Sent after the file: the tag of an installer, or nothing.
    pub tail: Vec<u8>,
}

impl Program {
    pub fn size(&self) -> u64 {
        self.len + self.tail.len() as u64
    }
}

#[derive(Clone)]
pub struct Agents {
    folder: Option<Arc<Path>>,
    /// By the name of the program. Each is read through once, and again when it or its signature changed.
    checked: Arc<Mutex<HashMap<String, Checked>>>,
    /// The programs that could not be read the last time, so the log says it once.
    unreadable: Arc<Mutex<HashSet<String>>>,
}

struct Checked {
    /// Length and time of the program and its signature.
    of: [(u64, Option<SystemTime>); 2],
    /// `None` when they do not belong together.
    version: Option<String>,
}

impl Agents {
    /// Without a folder there are no programs.
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder: folder.map(Arc::from),
            checked: Arc::default(),
            unreadable: Arc::default(),
        }
    }

    /// The systems whose agent is there, in the order of [`Target::ALL`].
    pub async fn targets(&self) -> Result<Vec<Target>, AgentsError> {
        let Some(folder) = self.folder.clone() else {
            return Ok(Vec::new());
        };
        blocking(move || {
            let mut found = Vec::new();
            for target in Target::ALL {
                if is_program(&folder.join(target.agent_file()))? {
                    found.push(target);
                }
            }
            Ok(found)
        })
        .await
    }

    /// The version of the agent for this system that an agent may replace itself with. The server
    /// only sees that the program is the one its signature file describes. Whether the signature is
    /// good the agent alone decides, with the key it was built with: whoever could change the
    /// programs of a server could change its judgement too.
    pub async fn signed_version(&self, target: Target) -> Result<Option<String>, AgentsError> {
        let Some(folder) = self.folder.clone() else {
            return Ok(None);
        };
        let checked = self.checked.clone();
        blocking(move || {
            // Held while the program is read: others wait instead of reading it too.
            let mut checked = checked.lock().unwrap_or_else(PoisonError::into_inner);
            let name = target.agent_file();
            let (program, signature) = (folder.join(&name), folder.join(name.clone() + SIGNATURE));
            if !is_program(&program)? || !is_program(&signature)? {
                checked.remove(&name);
                return Ok(None);
            }
            let look = |path| -> Result<_, AgentsError> {
                let metadata = std::fs::metadata(path).map_err(missing)?;
                Ok((metadata.len(), metadata.modified().ok()))
            };
            let of = [look(&program)?, look(&signature)?];
            if let Some(known) = checked.get(&name).filter(|known| known.of == of) {
                return Ok(known.version.clone());
            }
            let version = described(&name, &program, &signature)?;
            let known = version.clone();
            checked.insert(name, Checked { of, version });
            Ok(known)
        })
        .await
    }

    /// As [`Agents::signed_version`] for a list: a program that cannot be read is none to offer, and
    /// takes nothing else from whoever asks.
    pub async fn offered_version(&self, target: Target) -> Option<String> {
        let version = self.signed_version(target).await;
        let mut unreadable = self
            .unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match version {
            Ok(version) => {
                unreadable.remove(&target.agent_file());
                version
            }
            Err(error) => {
                if unreadable.insert(target.agent_file()) {
                    eprintln!("error: no update is offered: {error}");
                }
                None
            }
        }
    }

    /// A program by its name as the list of ADR 0004 has it, or its signature.
    pub async fn open(&self, name: &str) -> Result<Program, AgentsError> {
        if Target::of_file(name.strip_suffix(SIGNATURE).unwrap_or(name)).is_none() {
            return Err(AgentsError::Missing);
        }
        self.open_file(name.to_owned(), Vec::new()).await
    }

    /// The Windows agent with the invite behind its last byte. Only checks that it is an invite:
    /// whether it is still good, the enrollment says.
    pub async fn installer(&self, target: Target, invite: &str) -> Result<Program, AgentsError> {
        if target.platform != Platform::Windows {
            return Err(AgentsError::NotWindows);
        }
        // In its own form: without the spaces or line ends a copy brings along.
        let invite = invite.parse::<Invite>().map_err(|_| AgentsError::Invite)?;
        let tail = tag(&invite.to_string()).ok_or(AgentsError::Invite)?;
        self.open_file(target.agent_file(), tail).await
    }

    async fn open_file(&self, name: String, tail: Vec<u8>) -> Result<Program, AgentsError> {
        let Some(folder) = self.folder.clone() else {
            return Err(AgentsError::Missing);
        };
        blocking(move || {
            let path = folder.join(name);
            if !is_program(&path)? {
                return Err(AgentsError::Missing);
            }
            let file = File::open(&path).map_err(missing)?;
            // Swapped for something else between the two looks.
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(AgentsError::Missing);
            }
            Ok(Program {
                file,
                len: metadata.len(),
                tail,
            })
        })
        .await
    }
}

/// A file itself: a link could lead out of the folder, and a folder is no program.
fn is_program(path: &Path) -> Result<bool, AgentsError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type().is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The version its signature file gives a program, when name, size and SHA-256 are those of the file.
fn described(name: &str, program: &Path, signature: &Path) -> Result<Option<String>, AgentsError> {
    let mut text = Vec::new();
    File::open(signature)
        .map_err(missing)?
        .take(MAX_SIGNATURE_BYTES)
        .read_to_end(&mut text)?;
    let Ok(signed) = serde_json::from_slice::<SignedProgram>(&text) else {
        return Ok(None);
    };
    if !signed.is_well_formed() || signed.name != name {
        return Ok(None);
    }
    let file = File::open(program).map_err(missing)?;
    if file.metadata()?.len() != signed.size {
        return Ok(None);
    }
    let mut hash = Sha256::new();
    let mut file = file.take(MAX_PROGRAM_BYTES);
    let mut piece = vec![0; 64 * 1024];
    loop {
        match file.read(&mut piece) {
            Ok(0) => break,
            Ok(count) => hash.update(&piece[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    let same = hex(&hash.finalize()) == signed.sha256;
    Ok(same.then_some(signed.version))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `version` is after `than`. Both are numbers with points and maybe a build behind a `-`,
/// such as `0.2.0` or `0.2.0-3`; of anything else nobody knows.
pub fn is_newer(version: &str, than: &str) -> bool {
    let numbers = |version: &str| -> Option<Vec<u64>> {
        let numbers = version.split(['.', '-']).map(|part| part.parse().ok());
        numbers.collect()
    };
    match (numbers(version), numbers(than)) {
        (Some(version), Some(than)) => version > than,
        _ => false,
    }
}

fn missing(error: io::Error) -> AgentsError {
    match error.kind() {
        io::ErrorKind::NotFound => AgentsError::Missing,
        _ => AgentsError::Io(error),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AgentsError> + Send + 'static,
) -> Result<T, AgentsError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AgentsError::Io(io::Error::other(error)))?
}

#[cfg(test)]
mod tests {
    use hangar_backup_protocol::read_tag;

    use super::*;

    const INVITE: &str = "https://nas.local:8480/invite#ABCDEFGHJKLMNPQR";

    fn folder(test: &str) -> PathBuf {
        let folder = crate::place::place("agents").join(test);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[tokio::test]
    async fn only_programs_that_are_there_are_offered() {
        let folder = folder("offered");
        let linux: Target = "linux-x86_64".parse().unwrap();
        let windows: Target = "windows-aarch64".parse().unwrap();
        std::fs::write(folder.join(linux.agent_file()), b"ELF").unwrap();
        std::fs::write(folder.join(windows.agent_file()), b"MZ").unwrap();
        // A folder under a program's name is none.
        std::fs::create_dir(folder.join("hangar-backup-agent-macos-aarch64")).unwrap();
        let agents = Agents::new(Some(folder.clone()));
        assert_eq!(agents.targets().await.unwrap(), vec![windows, linux]);
        assert!(Agents::new(None).targets().await.unwrap().is_empty());
        let open = |name: &'static str| {
            let agents = agents.clone();
            async move { agents.open(name).await }
        };
        assert_eq!(
            open("hangar-backup-agent-linux-x86_64").await.unwrap().len,
            3
        );
        for name in [
            "hangar-backup-agent-macos-aarch64",
            "hangar-backup-agent-linux-aarch64",
            "../agents/hangar-backup-agent-linux-x86_64",
            "hangar-backup-tray-linux-x86_64",
        ] {
            assert!(
                matches!(open(name).await, Err(AgentsError::Missing)),
                "{name}"
            );
        }
    }

    #[test]
    fn only_a_higher_version_is_newer() {
        for (version, than) in [
            ("0.2.0", "0.1.0"),
            ("0.10.0", "0.9.9"),
            ("0.2.0-1", "0.2.0"),
            ("0.2.0-10", "0.2.0-9"),
        ] {
            assert!(is_newer(version, than), "{version} {than}");
            assert!(!is_newer(than, version), "{than} {version}");
        }
        for (version, than) in [
            ("0.2.0", "0.2.0"),
            ("0.3.0-beta", "0.1.0"),
            ("0.3.0", "dev"),
        ] {
            assert!(!is_newer(version, than), "{version} {than}");
        }
    }

    #[tokio::test]
    async fn only_a_program_its_signature_file_describes_counts() {
        let folder = folder("signed");
        let linux: Target = "linux-x86_64".parse().unwrap();
        let name = linux.agent_file();
        let (program, signature) = (folder.join(&name), folder.join(format!("{name}.sig")));
        let agents = Agents::new(Some(folder));
        let version = || agents.signed_version(linux);
        std::fs::write(&program, b"ELF").unwrap();
        assert_eq!(version().await.unwrap(), None, "no signature");
        let good = SignedProgram {
            name: name.clone(),
            version: "0.2.0".into(),
            size: 3,
            sha256: hex(&Sha256::digest(b"ELF")),
            signature: "0".repeat(128),
        };
        let write = |signed: &SignedProgram| {
            std::fs::write(&signature, serde_json::to_vec(signed).unwrap()).unwrap();
        };
        write(&good);
        assert_eq!(version().await.unwrap().as_deref(), Some("0.2.0"));
        let open = agents.open(&format!("{name}.sig")).await.unwrap();
        assert_eq!(open.len, std::fs::metadata(&signature).unwrap().len());
        // Another program of the same length, at another time.
        std::fs::write(&program, b"ELG").unwrap();
        let later = SystemTime::now() + std::time::Duration::from_secs(60);
        let file = File::options().write(true).open(&program).unwrap();
        file.set_modified(later).unwrap();
        assert_eq!(version().await.unwrap(), None, "another program");
        std::fs::write(&program, b"ELF").unwrap();
        let other = |change: fn(&mut SignedProgram)| {
            let mut signed = good.clone();
            change(&mut signed);
            signed
        };
        for wrong in [
            other(|signed| signed.name = "hangar-backup-agent-linux-aarch64".into()),
            other(|signed| signed.size = 4),
            other(|signed| signed.version = "0.2.0 beta 2".into()),
        ] {
            write(&wrong);
            assert_eq!(version().await.unwrap(), None, "{}", wrong.version);
        }
        std::fs::write(&signature, b"{").unwrap();
        assert_eq!(version().await.unwrap(), None, "no JSON");
        assert!(matches!(
            agents.open("other.sig").await,
            Err(AgentsError::Missing)
        ));
    }

    #[tokio::test]
    async fn an_installer_is_the_windows_agent_with_the_invite() {
        let folder = folder("installer");
        let windows: Target = "windows-x86_64".parse().unwrap();
        std::fs::write(folder.join(windows.agent_file()), b"MZ program").unwrap();
        let agents = Agents::new(Some(folder));
        let copied = format!(" {INVITE}\r\n");
        let program = agents.installer(windows, &copied).await.unwrap();
        assert_eq!(program.len, 10);
        assert_eq!(read_tag(&program.tail).unwrap().0, INVITE);
        assert_eq!(program.size(), 10 + program.tail.len() as u64);
        let linux = "linux-x86_64".parse().unwrap();
        assert!(matches!(
            agents.installer(linux, INVITE).await,
            Err(AgentsError::NotWindows)
        ));
        assert!(matches!(
            agents.installer(windows, "hello").await,
            Err(AgentsError::Invite)
        ));
        let arm = "windows-aarch64".parse().unwrap();
        assert!(matches!(
            agents.installer(arm, INVITE).await,
            Err(AgentsError::Missing)
        ));
    }
}
