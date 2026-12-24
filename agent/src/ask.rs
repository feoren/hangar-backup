//! How the icon beside the clock starts a backup. The agent may be a service of the system and the
//! icon belongs to whoever is signed in, so there is a channel between them: a named pipe on
//! Windows, a socket in the folder of the status elsewhere.
//!
//! It takes two things only: the number of a job the admin has set up, or one of a few fixed words
//! that pause the backups or let them go on. Nobody can name a folder, a target, a time or anything
//! else here, and what comes back is one word. With a service every user who
//! is signed in at the computer may ask; [`crate::service`] limits how often that starts something.

use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::watch;

use crate::log::log;

/// How long one who asks may take. After that the next one has their turn.
const PATIENCE: Duration = Duration::from_secs(2);
/// The digits of an `i64`, its sign and the end of the line; no word is longer.
const LONGEST: usize = 21;

/// What became of the wish for a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// It begins now, or after what runs.
    Queued,
    /// One of this job runs or waits already.
    Busy,
    /// The last one asked for here is less than a minute ago.
    Soon,
    /// The job runs programs, and its last run ended less than a quarter of an hour ago.
    HooksSoon,
    /// The agent has no such job that is switched on, or its server knows of no pauses.
    Unknown,
    /// The computer is paused: no backup begins before somebody goes on.
    Paused,
    /// The pause was made or ended.
    Done,
}

impl Asked {
    const ALL: [Self; 7] = [
        Self::Queued,
        Self::Busy,
        Self::Soon,
        Self::HooksSoon,
        Self::Unknown,
        Self::Paused,
        Self::Done,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Busy => "busy",
            Self::Soon => "soon",
            Self::HooksSoon => "hooks-soon",
            Self::Unknown => "unknown",
            Self::Paused => "paused",
            Self::Done => "done",
        }
    }
}

/// How long the icon may pause the backups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseFor {
    Hour,
    /// Until six o'clock of the next morning.
    Morning,
    /// Until somebody goes on.
    Open,
}

/// What one line of the channel asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wish {
    Backup(i64),
    /// `None` to go on.
    Pause(Option<PauseFor>),
}

impl Wish {
    const PAUSES: [(&'static str, Option<PauseFor>); 4] = [
        ("pause:hour", Some(PauseFor::Hour)),
        ("pause:morning", Some(PauseFor::Morning)),
        ("pause:open", Some(PauseFor::Open)),
        ("resume", None),
    ];

    fn read(line: &str) -> Option<Self> {
        let pause = Self::PAUSES.iter().find(|(word, _)| *word == line);
        match pause {
            Some((_, pause)) => Some(Self::Pause(*pause)),
            None => line.parse().ok().map(Self::Backup),
        }
    }
}

/// The icon's side: asks the agent that keeps its status in `dir` for a backup of this job. Fails
/// when no agent listens there. Blocks until the agent answers, on Windows without a limit, so not
/// for the thread that draws.
pub fn ask_for_backup(dir: &Path, job: i64) -> io::Result<Asked> {
    send(dir, &job.to_string())
}

/// As [`ask_for_backup`], to pause the backups of this computer, or to go on with `None`.
pub fn ask_for_pause(dir: &Path, pause: Option<PauseFor>) -> io::Result<Asked> {
    let found = Wish::PAUSES.iter().find(|(_, known)| *known == pause);
    // Every value is in the list.
    send(dir, found.map_or("resume", |(word, _)| word))
}

fn send(dir: &Path, line: &str) -> io::Result<Asked> {
    use io::{Read as _, Write as _};
    let mut agent = os::connect(dir, PATIENCE)?;
    agent.write_all(format!("{line}\n").as_bytes())?;
    let mut word = String::new();
    // One word and the end of its line: the agent closes only after this side has.
    let mut byte = [0];
    while word.len() < LONGEST && agent.read(&mut byte)? == 1 && byte[0] != b'\n' {
        word.push(char::from(byte[0]));
    }
    let known = Asked::ALL.into_iter().find(|asked| asked.word() == word);
    known.ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// The agent's side.
pub(crate) struct Channel(os::Listener);

impl Channel {
    /// `public`: everybody who is signed in at the computer may ask, not only the agent's own user.
    /// The lock of the agent's folder must be held: this takes the place of an earlier channel.
    pub fn open(dir: &Path, public: bool) -> io::Result<Self> {
        os::Listener::open(dir, public).map(Self)
    }

    /// Answers one after the other until the agent stops.
    pub async fn serve(
        mut self,
        mut shutdown: watch::Receiver<bool>,
        answer: impl Fn(Wish) -> Asked,
    ) {
        let mut told = false;
        loop {
            let next = tokio::select! {
                next = self.0.next() => next,
                _ = shutdown.wait_for(|stop| *stop) => return,
            };
            match next {
                // One who asks badly or goes away harms only themselves.
                Ok(asking) => {
                    let _ = tokio::time::timeout(PATIENCE, talk(asking, &answer)).await;
                }
                Err(error) => {
                    if !told {
                        log(format!("the icon cannot reach the agent: {error}"));
                        told = true;
                    }
                    tokio::time::sleep(PATIENCE).await;
                }
            }
        }
    }
}

async fn talk(
    mut asking: impl AsyncRead + AsyncWrite + Unpin,
    answer: impl Fn(Wish) -> Asked,
) -> io::Result<()> {
    let mut line = Vec::with_capacity(LONGEST);
    loop {
        match asking.read_u8().await? {
            b'\n' => break,
            _ if line.len() == LONGEST => return Err(io::ErrorKind::InvalidData.into()),
            byte => line.push(byte),
        }
    }
    let wish = std::str::from_utf8(&line)
        .ok()
        .and_then(Wish::read)
        .ok_or(io::ErrorKind::InvalidData)?;
    let word = answer(wish).word();
    asking.write_all(format!("{word}\n").as_bytes()).await?;
    asking.flush().await?;
    // The other side closes once it has read the word; closing first could take it away.
    let _ = asking.read_u8().await;
    Ok(())
}

#[cfg(windows)]
mod os {
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use hangar_backup_protocol::ChunkId;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA,
        READ_CONTROL, SECURITY_IDENTIFICATION, SYNCHRONIZE,
    };

    use crate::real;

    /// To read and to write, and not to make another pipe of the same name, which
    /// `GENERIC_WRITE` would include.
    const ASK: u32 =
        FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;

    /// Pipes lie in no folder, so the name tells whose agent it is.
    fn name(dir: &Path) -> OsString {
        let folder = dir.to_string_lossy().to_lowercase();
        let hash = ChunkId::of(folder.as_bytes()).to_string();
        format!(r"\\.\pipe\hangar-backup-{hash}").into()
    }

    pub struct Listener {
        name: OsString,
        rules: String,
        /// Waits for the next one who asks.
        free: Option<NamedPipeServer>,
    }

    impl Listener {
        pub fn open(dir: &Path, public: bool) -> io::Result<Self> {
            let who = match public {
                // Signed in at the computer, also through a remote desktop, never over the network.
                true => "IU".to_owned(),
                false => real::user_text()?,
            };
            let own = real::user_text()?;
            let rules = format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{own})(A;;{ASK:#x};;;{who})");
            let mut listener = Self {
                name: name(dir),
                rules,
                free: None,
            };
            // Fails when somebody else holds the name.
            listener.free = Some(listener.pipe(true)?);
            Ok(listener)
        }

        fn pipe(&self, first: bool) -> io::Result<NamedPipeServer> {
            let mut options = ServerOptions::new();
            options
                .first_pipe_instance(first)
                .reject_remote_clients(true);
            real::with_rules(&self.rules, |attributes| {
                // SAFETY: `attributes` points to valid `SECURITY_ATTRIBUTES` that outlive the call.
                unsafe { options.create_with_security_attributes_raw(&self.name, attributes) }
            })
        }

        pub async fn next(&mut self) -> io::Result<NamedPipeServer> {
            // Held here while it waits: dropped in the middle, the pipe is still there.
            if self.free.is_none() {
                // Nobody holds the name for this agent any more, so it has to be free again.
                self.free = Some(self.pipe(true)?);
            }
            let waited = match &self.free {
                Some(pipe) => pipe.connect().await,
                None => Err(io::ErrorKind::NotConnected.into()),
            };
            let taken = self.free.take();
            waited?;
            // The name stays taken: the next one is there before this one goes.
            self.free = self.pipe(false).ok();
            taken.ok_or_else(|| io::ErrorKind::NotConnected.into())
        }
    }

    /// Whether a pipe of this owner is the agent's. Anybody can make a pipe of the agent's name
    /// while the agent does not run, and would learn what the icon asks and answer it what they
    /// like. The system's and the administrators' is the service or one an administrator started;
    /// the user's own counts only for an agent of their own, whose folder is theirs.
    pub fn is_agents(owner: &str, user: &str, folder_owner: &str) -> bool {
        const SYSTEM: &str = "S-1-5-18";
        const ADMINISTRATORS: &str = "S-1-5-32-544";
        matches!(owner, SYSTEM | ADMINISTRATORS) || (owner == user && folder_owner == user)
    }

    fn check_owner(dir: &Path, pipe: &File) -> io::Result<()> {
        let folder = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir);
        let folder = match folder {
            Ok(folder) => real::owner_text(&folder)?,
            Err(_) => None,
        };
        let owner = real::owner_text(pipe)?.unwrap_or_default();
        match is_agents(&owner, &real::user_text()?, &folder.unwrap_or_default()) {
            true => Ok(()),
            // As if no agent listened: nothing is said to this pipe.
            false => Err(io::ErrorKind::NotFound.into()),
        }
    }

    pub fn connect(dir: &Path, patience: Duration) -> io::Result<File> {
        let begin = Instant::now();
        loop {
            let opened = OpenOptions::new()
                .access_mode(ASK)
                // Whoever listens learns who asks, and cannot act in their name.
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(name(dir));
            match opened {
                Err(error)
                    if error.raw_os_error() == Some(ERROR_PIPE_BUSY.cast_signed())
                        && begin.elapsed() < patience =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                opened => {
                    let pipe = opened?;
                    check_owner(dir, &pipe)?;
                    return Ok(pipe);
                }
            }
        }
    }
}

#[cfg(unix)]
mod os {
    use std::fs;
    use std::io;
    use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
    use std::os::unix::net::UnixStream as Asking;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use tokio::net::{UnixListener, UnixStream};

    const NAME: &str = "agent.sock";

    pub struct Listener {
        path: PathBuf,
        socket: UnixListener,
    }

    impl Listener {
        pub fn open(dir: &Path, public: bool) -> io::Result<Self> {
            let path = dir.join(NAME);
            // Left behind by an agent that was cut off.
            if fs::symlink_metadata(&path).is_ok_and(|found| found.file_type().is_socket()) {
                fs::remove_file(&path)?;
            }
            let socket = UnixListener::bind(&path)?;
            let mode = if public { 0o666 } else { 0o600 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))?;
            Ok(Self { path, socket })
        }

        pub async fn next(&mut self) -> io::Result<UnixStream> {
            self.socket.accept().await.map(|(asking, _)| asking)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    pub fn connect(dir: &Path, patience: Duration) -> io::Result<Asking> {
        let agent = Asking::connect(dir.join(NAME))?;
        // The agent answers others first.
        agent.set_read_timeout(Some(patience * 2))?;
        agent.set_write_timeout(Some(patience))?;
        Ok(agent)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::testutil::TempDir;

    /// A channel that notes what it is asked for.
    fn listen(dir: &Path, public: bool) -> (Arc<Mutex<Vec<i64>>>, watch::Sender<bool>) {
        let channel = Channel::open(dir, public).unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (stop, stopped) = watch::channel(false);
        let noted = asked.clone();
        tokio::spawn(channel.serve(stopped, move |wish| {
            let job = match wish {
                Wish::Backup(job) => job,
                Wish::Pause(None) => return Asked::Done,
                Wish::Pause(Some(_)) => return Asked::Paused,
            };
            noted.lock().unwrap().push(job);
            match job {
                1 => Asked::Queued,
                2 => Asked::Busy,
                3 => Asked::Soon,
                _ => Asked::Unknown,
            }
        }));
        (asked, stop)
    }

    async fn ask(dir: &Path, job: i64) -> io::Result<Asked> {
        let dir = dir.to_owned();
        tokio::task::spawn_blocking(move || ask_for_backup(&dir, job))
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_answer_comes_back() {
        for public in [false, true] {
            let dir = TempDir::new(if public { "ask-public" } else { "ask" });
            ask(dir.path(), 1).await.unwrap_err();
            let (asked, _stop) = listen(dir.path(), public);
            for (job, answer) in [
                (1, Asked::Queued),
                (2, Asked::Busy),
                (3, Asked::Soon),
                (i64::MIN, Asked::Unknown),
            ] {
                assert_eq!(ask(dir.path(), job).await.unwrap(), answer);
            }
            assert_eq!(*asked.lock().unwrap(), [1, 2, 3, i64::MIN]);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pauses_are_fixed_words_and_name_no_time() {
        let dir = TempDir::new("ask-pause");
        let (asked, _stop) = listen(dir.path(), false);
        for (pause, answer) in [
            (Some(PauseFor::Hour), Asked::Paused),
            (Some(PauseFor::Morning), Asked::Paused),
            (Some(PauseFor::Open), Asked::Paused),
            (None, Asked::Done),
        ] {
            let dir = dir.path().to_owned();
            let asked = tokio::task::spawn_blocking(move || ask_for_pause(&dir, pause));
            assert_eq!(asked.await.unwrap().unwrap(), answer, "{pause:?}");
        }
        assert!(asked.lock().unwrap().is_empty());
        for line in ["pause:5", "pause:", "Resume", " resume"] {
            assert_eq!(Wish::read(line), None, "{line:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn whoever_asks_badly_or_never_ends_holds_up_nobody_for_long() {
        let dir = TempDir::new("ask-bad");
        let (asked, _stop) = listen(dir.path(), false);
        let folder = dir.path().to_owned();
        let silent = tokio::task::spawn_blocking(move || {
            for text in ["\n", "one\n", "1 2\n", "99999999999999999999999999\n"] {
                let mut agent = os::connect(&folder, PATIENCE).unwrap();
                let _ = agent.write_all(text.as_bytes());
                let mut answer = String::new();
                // Closed without a word; how that shows differs by system.
                let _ = agent.read_to_string(&mut answer);
                assert_eq!(answer, "", "{text:?}");
            }
            os::connect(&folder, PATIENCE).unwrap()
        });
        let _silent = silent.await.unwrap();
        assert_eq!(ask(dir.path(), 1).await.unwrap(), Asked::Queued);
        assert_eq!(*asked.lock().unwrap(), [1]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_channel_ends_with_its_agent_and_can_be_opened_again() {
        let dir = TempDir::new("ask-again");
        for _ in 0..2 {
            let channel = Channel::open(dir.path(), false).unwrap();
            let (stop, stopped) = watch::channel(false);
            let serving = tokio::spawn(channel.serve(stopped, |_| Asked::Queued));
            assert_eq!(ask(dir.path(), 1).await.unwrap(), Asked::Queued);
            stop.send_replace(true);
            serving.await.unwrap();
            ask(dir.path(), 1).await.unwrap_err();
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_a_pipe_of_the_system_or_of_the_users_own_agent_is_spoken_to() {
        let (user, other) = ("S-1-5-21-1-2-3-1001", "S-1-5-21-1-2-3-1002");
        for owner in ["S-1-5-18", "S-1-5-32-544"] {
            assert!(os::is_agents(owner, user, "S-1-5-32-544"));
        }
        assert!(os::is_agents(user, user, user));
        // The user's own pipe in front of the service: its folder is not theirs.
        assert!(!os::is_agents(user, user, "S-1-5-32-544"));
        assert!(!os::is_agents(other, user, user));
        assert!(!os::is_agents(other, user, other));
        assert!(!os::is_agents("", user, ""));
    }

    /// Nobody takes the place of an agent that runs.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_name_of_a_pipe_is_taken_once() {
        let dir = TempDir::new("ask-taken");
        let _first = Channel::open(dir.path(), true).unwrap();
        assert!(Channel::open(dir.path(), true).is_err());
    }
}
