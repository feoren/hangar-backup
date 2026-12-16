//! The agent as a service of the system: installing, removing and running it. It starts with the
//! computer, also when nobody signs in, and reads and restores what belongs to any user.
//!
//! Whatever decides what the service does lies where only an administrator can write: the programs,
//! the access to the server and the schedule. So nothing is taken over from the folder of a user
//! either, not even a connection that is there: it could name a server of somebody else's choice.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::{connect, log, Access, ConnectError, Settings};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
use windows as os;

#[derive(Debug, thiserror::Error)]
pub enum SystemError {
    #[error("only an administrator can do this{}", hint())]
    NotAdmin,
    #[error("the first installation needs an invite from the web interface")]
    NoInvite,
    #[error("the agent is not installed as a service")]
    NotInstalled,
    #[error("the service did not start; see {0}")]
    NotRunning(String),
    #[error("{0}")]
    Connect(#[from] ConnectError),
    #[error("{what}: {source}")]
    Io { what: String, source: io::Error },
    #[error("{0}")]
    System(String),
}

fn hint() -> &'static str {
    match cfg!(windows) {
        true => "; open the terminal as administrator",
        false => "; use sudo",
    }
}

fn failed(what: impl Into<String>) -> impl FnOnce(io::Error) -> SystemError {
    let what = what.into();
    move |source| SystemError::Io { what, source }
}

/// Where the service has its things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The folder that holds the others, where they are not folders of the system.
    pub base: PathBuf,
    /// The program of the service.
    pub agent: PathBuf,
    /// The icon beside the clock, which every user starts.
    pub tray: Option<PathBuf>,
    /// The access to the server, the schedule and the log: for the system and administrators only.
    pub data: PathBuf,
    /// What the icon reads: every user may.
    pub status: PathBuf,
}

impl Layout {
    pub fn system() -> Result<Self, SystemError> {
        os::layout()
    }

    pub fn settings(&self) -> Settings {
        Settings {
            status_dir: self.status.clone(),
            ..Settings::new(self.data.clone())
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn log(&self) -> PathBuf {
        self.data.join("agent.log")
    }
}

/// Installs this program as a service and starts it. An installed one is replaced by this version
/// and keeps its connection, unless there is a new invite and `replace`. One that runs goes on
/// until the new one is ready, and again when anything after that fails.
pub async fn install(
    invite: Option<&str>,
    name: Option<&str>,
    replace: bool,
) -> Result<Layout, SystemError> {
    os::check_admin()?;
    let layout = Layout::system()?;
    // Before anything is changed.
    match (invite, Access::exists(&layout.data)) {
        (None, false) => return Err(SystemError::NoInvite),
        (Some(_), true) if !replace => return Err(ConnectError::AlreadyConnected.into()),
        (Some(invite), _) => connect::check(invite, name).map(drop)?,
        (None, true) => {}
    }
    os::make_folders(&layout)?;
    if let Some(invite) = invite {
        connect::connect(&layout.settings(), invite, name, replace).await?;
    }
    let mut programs = programs(&layout)?;
    exchange(
        &mut programs,
        os::stop,
        || os::register(&layout),
        || os::start(&layout),
    )?;
    // The backups need no icon.
    if let Err(error) = os::show_icon(&layout) {
        log(format!("the icon beside the clock: {error}"));
    }
    Ok(layout)
}

/// Stops and removes the service. The connection stays for another installation unless
/// `with_data`. Returns the files that are in use and stay, such as a running icon.
pub fn uninstall(with_data: bool) -> Result<Vec<PathBuf>, SystemError> {
    os::check_admin()?;
    let layout = Layout::system()?;
    os::stop()?;
    let registered = os::unregister()?;
    remove(&layout, with_data, registered)
}

/// Also what an earlier removal left behind.
fn remove(layout: &Layout, with_data: bool, registered: bool) -> Result<Vec<PathBuf>, SystemError> {
    let mut found = registered;
    let mut left = Vec::new();
    for path in std::iter::once(&layout.agent)
        .chain(&layout.tray)
        .flat_map(|program| remains(program))
    {
        found = true;
        if std::fs::remove_file(&path).is_err() {
            left.push(path);
        }
    }
    let mut data = Ok(());
    // The secrets first.
    for folder in [&layout.data, &layout.status] {
        if with_data {
            match std::fs::remove_dir_all(folder) {
                Ok(()) => found = true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    data = data.and(Err(failed(folder.display().to_string())(error)));
                }
            }
        }
    }
    // Only when nothing is left in them; on Linux they are the system's.
    for folder in layout.agent.ancestors().skip(1).take(2) {
        if folder.starts_with(&layout.base) {
            let _ = std::fs::remove_dir(folder);
        }
    }
    data?;
    match found {
        true => Ok(left),
        false => Err(SystemError::NotInstalled),
    }
}

/// Runs the service until the system stops it. Only the system calls this.
pub fn serve() -> Result<(), SystemError> {
    os::serve(&Layout::system()?)
}

/// This program, and the icon when it lies beside it, written beside the places they will have.
fn programs(layout: &Layout) -> Result<Vec<Program>, SystemError> {
    let own = std::env::current_exe().map_err(failed("this program"))?;
    let mut programs = vec![Program::new(&own, &layout.agent, true)?];
    if let Some(to) = &layout.tray {
        if let Some(tray) = to.file_name().map(|name| own.with_file_name(name)) {
            if tray.exists() {
                programs.push(Program::new(&tray, to, false)?);
            }
        }
    }
    Ok(programs)
}

/// Puts the new programs in the place of the old ones while the service stands still. When that
/// fails, the old ones are there again and run.
fn exchange(
    programs: &mut [Program],
    stop: impl Fn() -> Result<(), SystemError>,
    register: impl FnOnce() -> Result<(), SystemError>,
    start: impl Fn() -> Result<(), SystemError>,
) -> Result<(), SystemError> {
    let replace = || {
        stop()?;
        for program in programs.iter_mut() {
            match program.place() {
                // Somebody holds the icon open. The backups need no icon.
                Err(error) if !program.needed => {
                    log(format!("{}: {error}", program.to.display()));
                }
                placed => placed.map_err(failed(program.to.display().to_string()))?,
            }
        }
        register()
    };
    if let Err(error) = replace() {
        for program in programs.iter_mut() {
            program.take_back();
        }
        // The first failure counts. There may also be no earlier one to start.
        let _ = start();
        return Err(error);
    }
    let started = start();
    // A first installation stays as it is, with its log.
    let before = |program: &Program| program.needed && program.old.is_some();
    if started.is_err() && programs.iter().any(before) {
        // It may still be about to start again.
        let _ = stop();
        for program in programs.iter_mut() {
            program.take_back();
        }
        let _ = start();
    }
    started
}

/// A new version of a program on its way to its place.
struct Program {
    /// Nothing works without it.
    needed: bool,
    to: PathBuf,
    /// Complete, and goes away with this unless it was placed.
    new: Option<PathBuf>,
    /// The version before. Windows replaces no program that runs, but moves it.
    old: Option<PathBuf>,
    placed: bool,
}

impl Program {
    fn new(from: &Path, to: &Path, needed: bool) -> Result<Self, SystemError> {
        let mut program = Self {
            needed,
            to: to.to_owned(),
            new: None,
            old: None,
            placed: false,
        };
        let real = |path: &Path| path.canonicalize().ok();
        let copied = if real(from).is_some() && real(from) == real(to) {
            File::open(to).and_then(|file| os::own(&file))
        } else {
            let new = to.with_added_extension("new");
            let copied = copy(from, &new);
            program.new = Some(new);
            copied
        };
        copied.map_err(failed(to.display().to_string()))?;
        Ok(program)
    }

    fn place(&mut self) -> io::Result<()> {
        let Some(new) = &self.new else {
            return Ok(());
        };
        if self.to.exists() {
            let old = free_name(&self.to)?;
            std::fs::rename(&self.to, &old)?;
            self.old = Some(old);
        }
        if let Err(error) = std::fs::rename(new, &self.to) {
            self.take_back();
            return Err(error);
        }
        self.new = None;
        self.placed = true;
        Ok(())
    }

    /// The version before has its place again.
    fn take_back(&mut self) {
        if std::mem::take(&mut self.placed) {
            // Aside first: Windows deletes no program that still runs, but moves it.
            let new = self.to.with_added_extension("new");
            let _ = std::fs::rename(&self.to, &new);
            self.new = Some(new);
        }
        if let Some(old) = self.old.take() {
            let _ = std::fs::rename(old, &self.to);
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // An old version that still runs goes with the next installation.
        for path in [&self.new, &self.old].into_iter().flatten() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Only the content: whose the file was and what others might do with it must not come along.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    // The program that runs, whatever its path leads to by now.
    let own = Path::new("/proc/self/exe");
    let is_own = std::env::current_exe().is_ok_and(|path| path == from);
    let mut source = match cfg!(target_os = "linux") && is_own {
        true => File::open(own)?,
        false => File::open(from)?,
    };
    let _ = std::fs::remove_file(to);
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut target = options.open(to)?;
    io::copy(&mut source, &mut target)?;
    os::own(&target)?;
    target.sync_all()
}

/// The program and what updates left beside it.
fn remains(program: &Path) -> impl Iterator<Item = PathBuf> {
    let name = program.file_name().unwrap_or_default().to_owned();
    let is_one = move |found: &OsStr| {
        let (Some(found), Some(name)) = (found.to_str(), name.to_str()) else {
            return false;
        };
        found.strip_prefix(name).is_some_and(|rest| {
            matches!(rest, "" | ".new") || {
                let number = rest.strip_prefix(".old");
                number.is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
            }
        })
    };
    let listed = program
        .parent()
        .and_then(|folder| std::fs::read_dir(folder).ok());
    let entries = listed.into_iter().flatten().flatten();
    entries
        .filter(move |entry| is_one(&entry.file_name()))
        .map(|entry| entry.path())
}

/// For the version before. The one before that may still run under the first of these names.
fn free_name(program: &Path) -> io::Result<PathBuf> {
    let new = program.with_added_extension("new");
    for path in remains(program).filter(|path| *path != new && path != program) {
        let _ = std::fs::remove_file(path);
    }
    let mut names = (0..1000).map(|number| match number {
        0 => program.with_added_extension("old"),
        _ => program.with_added_extension(format!("old{number}")),
    });
    let free = names.find(|name| !name.exists());
    free.ok_or_else(|| io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;

    use super::*;
    use crate::testutil::TempDir;

    fn names(dir: &TempDir) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// Replaces `agent` by `source`. `fails`: the step that does not work. Returns what was called.
    fn update(dir: &TempDir, fails: &str) -> (Result<(), SystemError>, Vec<&'static str>) {
        let called = RefCell::new(Vec::new());
        let step = |name: &'static str| {
            called.borrow_mut().push(name);
            match name == fails {
                true => Err(SystemError::System("broken".into())),
                false => Ok(()),
            }
        };
        let (from, to) = (dir.path().join("source"), dir.path().join("agent"));
        let mut programs = vec![Program::new(&from, &to, true).unwrap()];
        let result = exchange(
            &mut programs,
            || step("stop"),
            || step("register"),
            || step("start"),
        );
        drop(programs);
        (result, called.into_inner())
    }

    #[test]
    fn a_program_takes_the_place_of_the_one_before() {
        let dir = TempDir::new("system-copy");
        let agent = dir.path().join("agent");
        for version in ["one", "two"] {
            fs::write(dir.path().join("source"), version).unwrap();
            let (result, called) = update(&dir, "");
            result.unwrap();
            assert_eq!(called, ["stop", "register", "start"]);
            assert_eq!(fs::read_to_string(&agent).unwrap(), version);
            assert_eq!(names(&dir), ["agent", "source"]);
        }
        // Installed from its own place.
        let program = Program::new(&agent, &agent, true).unwrap();
        assert!(program.new.is_none());
        drop(program);
        assert_eq!(fs::read_to_string(&agent).unwrap(), "two");
    }

    #[test]
    fn the_one_before_runs_again_when_an_update_fails() {
        let dir = TempDir::new("system-fails");
        fs::write(dir.path().join("agent"), "old").unwrap();
        fs::write(dir.path().join("source"), "new").unwrap();
        for fails in ["stop", "register", "start"] {
            let (result, called) = update(&dir, fails);
            result.unwrap_err();
            if fails == "start" {
                assert_eq!(called, ["stop", "register", "start", "stop", "start"]);
            }
            assert_eq!(*called.last().unwrap(), "start", "{fails}");
            assert_eq!(
                fs::read_to_string(dir.path().join("agent")).unwrap(),
                "old",
                "{fails}"
            );
            assert_eq!(names(&dir), ["agent", "source"], "{fails}");
        }
        // Nothing can take a place that is a folder with something in it.
        fs::remove_file(dir.path().join("agent")).unwrap();
        let (result, called) = update(&dir, "register");
        result.unwrap_err();
        assert_eq!(called, ["stop", "register", "start"]);
        assert_eq!(names(&dir), ["source"], "the first installation");
        // Its program stays to look into, as nothing else could run.
        let (result, called) = update(&dir, "start");
        result.unwrap_err();
        assert_eq!(called, ["stop", "register", "start"]);
        assert_eq!(names(&dir), ["agent", "source"]);
    }

    #[test]
    fn the_connection_can_be_removed_after_the_service() {
        let dir = TempDir::new("system-remove");
        let base = dir.path().join("base");
        let layout = Layout {
            agent: base.join("service/agent"),
            tray: Some(base.join("tray")),
            data: base.join("data"),
            status: base.join("status"),
            base,
        };
        let nothing = remove(&layout, true, false);
        assert!(matches!(nothing, Err(SystemError::NotInstalled)));
        for folder in ["service", "data", "status"] {
            fs::create_dir_all(layout.base.join(folder)).unwrap();
        }
        for file in ["service/agent", "service/agent.old3", "tray", "data/token"] {
            fs::write(layout.base.join(file), "").unwrap();
        }
        assert!(remove(&layout, false, true).unwrap().is_empty());
        assert!(layout.data.join("token").exists());
        assert!(!layout.agent.parent().unwrap().exists());
        let again = remove(&layout, false, false);
        assert!(matches!(again, Err(SystemError::NotInstalled)));
        assert!(remove(&layout, true, false).unwrap().is_empty());
        assert!(!layout.base.exists());
    }

    /// The icon of an earlier version runs until its user signs out.
    #[cfg(windows)]
    #[test]
    fn a_program_that_runs_is_replaced_again_and_again() {
        let dir = TempDir::new("system-running");
        let agent = dir.path().join("agent");
        let shell = std::path::PathBuf::from(std::env::var_os("ComSpec").unwrap());
        fs::copy(&shell, &agent).unwrap();
        let mut running = Vec::new();
        for _ in 0..3 {
            let waiting = std::process::Command::new(&agent)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            running.push(waiting);
            fs::copy(&shell, dir.path().join("source")).unwrap();
            update(&dir, "").0.unwrap();
        }
        assert_eq!(remains(&agent).count(), 4);
        for mut program in running {
            drop(program.stdin.take());
            program.wait().unwrap();
        }
        update(&dir, "").0.unwrap();
        assert_eq!(names(&dir), ["agent", "source"]);
    }

    /// From a disk where everybody may write everything.
    #[cfg(unix)]
    #[test]
    fn the_rights_of_the_source_do_not_come_along() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TempDir::new("system-mode");
        let source = dir.path().join("source");
        fs::write(&source, "new").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o777)).unwrap();
        update(&dir, "").0.unwrap();
        let agent = fs::metadata(dir.path().join("agent")).unwrap();
        assert_eq!(agent.permissions().mode() & 0o7777, 0o755);
    }

    #[test]
    fn only_our_own_files_are_taken_for_remains() {
        let dir = TempDir::new("system-remains");
        let ours = ["agent", "agent.new", "agent.old", "agent.old12"];
        let others = ["agent.older", "agent.txt", "agents", "other"];
        for name in ours.iter().chain(&others) {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let mut found: Vec<PathBuf> = remains(&dir.path().join("agent")).collect();
        found.sort();
        assert_eq!(found, ours.map(|name| dir.path().join(name)));
    }

    #[test]
    fn the_secrets_do_not_lie_where_every_user_reads() {
        let layout = Layout::system().unwrap();
        assert!(layout.data.is_absolute() && layout.agent.is_absolute());
        if cfg!(not(target_os = "linux")) {
            assert!(!layout.data.starts_with(&layout.status));
            assert!(!layout.status.starts_with(&layout.data));
        }
        assert_eq!(layout.settings().dir, layout.data);
        assert_eq!(layout.settings().status_dir, layout.status);
    }
}
