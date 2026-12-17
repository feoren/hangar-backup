//! The agent programs the server hands out, and the Windows agent with an invite appended
//! (ADR 0004). Only the names of [`Target`] are looked up, never a path from a client.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hangar_backup_protocol::agent::Platform;
use hangar_backup_protocol::{tag, Invite, Target};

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
}

impl Agents {
    /// Without a folder there are no programs.
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder: folder.map(Arc::from),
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

    /// A program by its name as the list of ADR 0004 has it.
    pub async fn open(&self, name: &str) -> Result<Program, AgentsError> {
        if Target::of_file(name).is_none() {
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
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp/agents")
            .join(test);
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
