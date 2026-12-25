//! The agent as a service of the system: installing, removing and running it. It starts with the
//! computer, also when nobody signs in, and reads and restores what belongs to any user.
//!
//! Whatever decides what the service does lies where only an administrator can write: the programs,
//! the access to the server and the schedule. So nothing is taken over from the folder of a user
//! either, not even a connection that is there: it could name a server of somebody else's choice.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use hangar_backup_protocol::agent::Platform;
use hangar_backup_protocol::{Target, VERSION};

use crate::api::{Api, ApiError};
use crate::control::Control;
use crate::place::Places;
use crate::setup::tag_of;
use crate::{connect, log, update, Access, ConnectError, Settings};

#[cfg(windows)]
mod menu;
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
    #[error("Windows did not grant the administrator rights")]
    ElevationDeclined,
    #[error(
        "installed, but the server no longer knows this computer, so nothing is backed up: \
         connect it again with a new invite from the web interface (install <invite> --replace)"
    )]
    Removed,
}

/// Where `install` takes the icon from when it brings one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconSource {
    /// A file beside this program, else the server. For somebody who put both there.
    BesideOrServer,
    /// Always the server: beside a program from the internet lies whatever somebody put there.
    Server,
}

/// With `install`: what a package of the system runs.
pub const PACKAGE_ARGUMENT: &str = "--from-package";

/// How long the installation waits to hear whether the server still knows the device.
const ASK_KNOWN_WITHIN: Duration = Duration::from_secs(20);

/// The icon is a few MB; more is not it.
const MAX_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024;

/// The invite the server appended to this program, if it did.
#[cfg(windows)]
pub fn own_invite() -> Result<Option<String>, SystemError> {
    crate::setup::own_invite().map_err(failed("this program"))
}

/// Whether this program runs elevated (the token says so, not whether a call is allowed).
#[cfg(windows)]
pub fn is_admin() -> bool {
    os::is_elevated()
}

/// Runs this program again with administrator rights and the argument, waits and returns its
/// exit code.
#[cfg(windows)]
pub fn run_elevated(argument: &str) -> Result<u32, SystemError> {
    os::run_elevated(argument)
}

/// Fails when this program does not run as an administrator or root.
pub fn check_admin() -> Result<(), SystemError> {
    os::check_admin()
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

/// The folders whose content no backup reads, see [`Private`]: also those of an installed service
/// when this agent runs by hand.
pub(crate) fn private_folders(dir: &Path, status_dir: &Path) -> Vec<PathBuf> {
    let mut folders = vec![dir.to_owned(), status_dir.to_owned()];
    if let Ok(layout) = Layout::system() {
        folders.extend([layout.data, layout.status]);
    }
    folders
}

/// What no restore may write to: the agent's folders, the installed programs and the files that
/// make the system start them, also of a service when this agent runs by hand.
pub(crate) fn own_places(dir: &Path, status_dir: &Path) -> Places {
    let mut places = Places {
        folders: vec![dir.to_owned(), status_dir.to_owned()],
        files: std::env::current_exe().into_iter().collect(),
    };
    if let Ok(layout) = Layout::system() {
        // On Linux the programs lie in folders of the system, the rest of which is not the agent's.
        match cfg!(target_os = "linux") {
            true => places.folders.push(layout.data),
            false => places.folders.push(layout.base),
        }
        // An update writes the program beside its place and keeps the one before there.
        places
            .files
            .push(update::beside(&layout.agent, update::NEW));
        places
            .files
            .push(update::beside(&layout.agent, update::OLD));
        places.files.push(layout.agent);
        places.files.extend(layout.tray);
    }
    #[cfg(target_os = "linux")]
    {
        places.folders.push(os::DROP_INS.into());
        places.files.extend(os::SERVICE_FILES.map(PathBuf::from));
    }
    #[cfg(target_os = "macos")]
    places.files.extend(os::SERVICE_FILES.map(PathBuf::from));
    places
}

/// Whether the server says that it no longer knows the device of the access in `settings`.
/// `false` also without an answer: an installation needs no server.
pub async fn removed_on_server(settings: &Settings) -> bool {
    let Ok(access) = Access::load(&settings.dir) else {
        return false;
    };
    let api = Api::new(
        &access.address,
        access.fingerprint,
        Some(access.token),
        settings.timing,
    );
    let Ok(api) = api else {
        return false;
    };
    // A restore that does not exist: the sign-in comes first, and nothing is changed by asking.
    let control = Control::idle();
    let asked = api.restore_entries(0, 0, &control);
    let answer = tokio::time::timeout(ASK_KNOWN_WITHIN, asked).await;
    matches!(answer, Ok(Err(ApiError::Removed)))
}

/// Installs this program as a service and starts it. An installed one is replaced by this version
/// and keeps its connection, unless there is a new invite and `replace`. One that runs goes on
/// until the new one is ready, and again when anything after that fails.
pub async fn install(
    invite: Option<&str>,
    name: Option<&str>,
    replace: bool,
    icon: IconSource,
) -> Result<Layout, SystemError> {
    os::check_admin()?;
    let layout = Layout::system()?;
    // Before anything is changed.
    match (invite, Access::exists(&layout.data)) {
        (None, false) => return Err(SystemError::NoInvite),
        (Some(_), true) if !replace => return Err(ConnectError::AlreadyConnected.into()),
        (Some(invite), _) => connect::check(invite, name).map(drop)?,
        // A file that others could have changed names a server nobody chose.
        (None, true) => keep_access(&layout.data)?,
    }
    os::make_folders(&layout)?;
    // An update that was under way is over: this program takes its place.
    update::forget(&layout.data);
    if let Some(invite) = invite {
        connect::connect(&layout.settings(), invite, name, replace).await?;
    }
    let own = std::env::current_exe().map_err(failed("this program"))?;
    let programs = programs(&layout, &own, icon == IconSource::BesideOrServer)?;
    set_up(&layout, programs, true).await?;
    // The backups need no icon.
    if let Err(error) = os::show_icon(&layout) {
        log(format!("the icon beside the clock: {error}"));
    }
    // A new invite has just made the device; a kept connection may be to one that is gone.
    if invite.is_none() && removed_on_server(&layout.settings()).await {
        return Err(SystemError::Removed);
    }
    Ok(layout)
}

/// What [`install_package`] did.
#[derive(Debug)]
pub struct Packaged {
    pub layout: Layout,
    /// Without a connection the service waits for `install <invite>`.
    pub connected: bool,
    /// The installed program is newer than the one of the package and stays.
    pub kept_newer: bool,
    /// The server no longer knows the device. The package is installed all the same: failing it
    /// would leave the old program, or a package the system calls broken.
    pub removed: bool,
}

/// The installation a package of the system makes: the same places and service as [`install`], but
/// without an invite. A connection that is there stays. An installed program that is newer than this
/// one, because it updated itself, is not replaced: it sets the service up itself.
///
/// The icon is not started here: a package runs as the system, which must not start a program with a
/// window in somebody's session. It comes with the next sign-in. A first installation that fails is
/// taken away again; one that was there before, with or without a package, stays.
pub async fn install_package() -> Result<Packaged, SystemError> {
    os::check_admin()?;
    let layout = Layout::system()?;
    let connected = Access::exists(&layout.data);
    let own = std::env::current_exe().map_err(failed("this program"))?;
    let kept_newer = installed_version(&layout.agent) > version_key(VERSION);
    if kept_newer {
        let status = std::process::Command::new(&layout.agent)
            .args(["install", PACKAGE_ARGUMENT])
            .status()
            .map_err(failed(layout.agent.display().to_string()))?;
        if !status.success() {
            return Err(SystemError::System(format!(
                "the installed, newer agent could not set up its service: {status}"
            )));
        }
    } else {
        if connected {
            keep_access(&layout.data)?;
        }
        // Before anything is written: nothing of an installation is there yet.
        let first = !layout.agent.exists();
        os::make_folders(&layout)?;
        update::forget(&layout.data);
        let programs = programs(&layout, &own, true)?;
        let done = set_up(&layout, programs, connected).await;
        if done.is_err() && first {
            take_away(&layout);
        }
        done?;
    }
    let removed = connected && removed_on_server(&layout.settings()).await;
    Ok(Packaged {
        layout,
        connected,
        kept_newer,
        removed,
    })
}

/// What a failed first installation left behind, as far as it can be removed. The connection and
/// the log stay.
fn take_away(layout: &Layout) {
    let removed = os::stop()
        .and_then(|()| os::unregister())
        .and_then(|registered| remove(layout, false, registered));
    if let Err(error) = removed {
        log(format!("the failed installation was not removed: {error}"));
    }
}

/// `X.Y.Z-Build` as numbers to compare.
fn version_key(version: &str) -> Option<([u32; 3], u32)> {
    let build = version.split_once('-').map_or(Ok(0), |(_, b)| b.parse());
    Some((update::numbers(update::base(version))?, build.ok()?))
}

/// What the installed program says of itself; `None` without one that answers.
fn installed_version(program: &Path) -> Option<([u32; 3], u32)> {
    let output = std::process::Command::new(program)
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout);
    version_key(text.split_whitespace().nth(1)?)
}

/// Puts the programs in place and registers the service; it starts only with a connection.
async fn set_up(
    layout: &Layout,
    mut programs: Vec<Program>,
    connected: bool,
) -> Result<(), SystemError> {
    // Only the program itself is there: the icon comes from the server of the connection.
    if connected && programs.len() == 1 {
        programs.extend(fetch_icon(layout).await);
    }
    exchange(
        &mut programs,
        os::stop,
        || os::register(layout),
        || match connected {
            true => os::start(layout),
            false => Ok(()),
        },
    )
}

/// Whether the access file of an earlier installation can be kept. One that belongs to the single
/// user who installed it, as an old installation made it with UAC off or as the built-in
/// administrator, goes to the administrators first, because the service does not trust that user;
/// any other owner is refused.
fn keep_access(dir: &Path) -> Result<(), ConnectError> {
    if Access::take_over(dir)? {
        log("the access file of an earlier installation now belongs to the administrators".into());
    }
    Access::check_protected(dir)?;
    Ok(())
}

/// Stops and removes the service. The connection stays for another installation unless
/// `with_data`. Returns the files that are in use and stay, such as a running icon.
pub fn uninstall(with_data: bool) -> Result<Vec<PathBuf>, SystemError> {
    os::check_admin()?;
    let layout = Layout::system()?;
    os::stop()?;
    crate::wake::remove_all();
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
    // Also when the data stays: an icon that still runs must not miss an agent that was removed.
    crate::status::forget(&layout.status);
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
fn programs(layout: &Layout, own: &Path, beside: bool) -> Result<Vec<Program>, SystemError> {
    let mut programs = vec![Program::new(own, &layout.agent, true)?];
    if let Some(to) = layout.tray.as_ref().filter(|_| beside) {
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

    fn downloaded(content: &[u8], to: &Path) -> io::Result<Self> {
        let new = to.with_added_extension("new");
        let saved = save(content, &new);
        // Also a partial file goes away with this.
        let program = Self {
            needed: false,
            to: to.to_owned(),
            new: Some(new),
            old: None,
            placed: false,
        };
        saved.map(|()| program)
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

/// A program the server handed out, written beside the place it will have. An agent built with the
/// key of the releases takes only a signed one of its own version, like an update; without a key
/// nothing comes of it that does not look like a program.
async fn download_program(
    api: &Api,
    file: &str,
    to: &Path,
    platform: Platform,
) -> Result<Program, String> {
    let keys = update::built_keys();
    let bytes = match keys.is_empty() {
        true => api
            .download(file, MAX_DOWNLOAD_BYTES)
            .await
            .map_err(|error| error.to_string())?,
        false => update::fetch(api, &keys, file, update::base(VERSION))
            .await
            .map_err(|error| error.to_string())?
            .into(),
    };
    if !looks_like_program(platform, &bytes) {
        return Err("what the server sent is not a program".into());
    }
    Program::downloaded(&bytes, to).map_err(|error| error.to_string())
}

/// Windows programs start with "MZ", macOS programs with a Mach-O or fat header; a page of a proxy
/// or an error message does not.
fn looks_like_program(platform: Platform, bytes: &[u8]) -> bool {
    const MACH_O: [[u8; 4]; 4] = [
        [0xcf, 0xfa, 0xed, 0xfe],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xca, 0xfe, 0xba, 0xbe],
        [0xbe, 0xba, 0xfe, 0xca],
    ];
    match platform {
        Platform::Windows => bytes.starts_with(b"MZ"),
        Platform::Macos => MACH_O.iter().any(|magic| bytes.starts_with(magic)),
        Platform::Linux => true,
    }
}

/// The icon, when none lies beside this program. Without it the backups run all the same, so a
/// failure is only told.
async fn fetch_icon(layout: &Layout) -> Option<Program> {
    let to = layout.tray.as_deref()?;
    let target = Target::this()?;
    let file = target.tray_file()?;
    let fetched = async {
        let access = Access::load(&layout.data).map_err(|error| error.to_string())?;
        let api = Api::new(
            &access.address,
            access.fingerprint,
            None,
            layout.settings().timing,
        )
        .map_err(|error| error.to_string())?;
        download_program(&api, &file, to, target.platform).await
    };
    match fetched.await {
        Ok(program) => Some(program),
        Err(error) => {
            log(format!(
                "the icon beside the clock is missing, the backups run without it: {error}"
            ));
            None
        }
    }
}

/// Only the content: whose the file was and what others might do with it must not come along. A
/// tag with an invite at the end stays behind.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    // The program that runs, whatever its path leads to by now.
    let own = Path::new("/proc/self/exe");
    let is_own = std::env::current_exe().is_ok_and(|path| path == from);
    let mut source = match cfg!(target_os = "linux") && is_own {
        true => File::open(own)?,
        false => File::open(from)?,
    };
    let kept = match tag_of(&mut source)? {
        Some((_, tag)) => source.metadata()?.len().saturating_sub(tag as u64),
        None => u64::MAX,
    };
    save(source.take(kept), to)
}

/// Complete or not there: only this user may read it until the system has given it its rules.
fn save(mut content: impl Read, to: &Path) -> io::Result<()> {
    let _ = std::fs::remove_file(to);
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut target = options.open(to)?;
    io::copy(&mut content, &mut target)?;
    os::own(&target)?;
    target.sync_all()
}

/// Writes a program an update brought, complete and synced, with the rights of an installed one.
pub(crate) fn save_program(content: &[u8], to: &Path) -> io::Result<()> {
    save(content, to)
}

/// Puts `content` in the place of the program `to`, which may run; the one before goes as soon as
/// it can.
pub(crate) fn replace_program(content: &[u8], to: &Path) -> io::Result<()> {
    Program::downloaded(content, to)?.place()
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

    /// Paths only: nothing is made or written.
    #[test]
    fn a_restore_keeps_out_of_the_agents_folders_the_programs_and_the_service_files() {
        let (dir, status) = (Path::new("data-folder"), Path::new("status-folder"));
        let places = own_places(dir, status);
        let layout = Layout::system().unwrap();
        let own = std::env::current_exe().unwrap();
        let mut folders = vec![dir.to_owned(), status.to_owned()];
        let beside = |extension| layout.agent.with_added_extension(extension);
        let mut files = vec![own, beside("new"), beside("old"), layout.agent.clone()];
        files.extend(layout.tray);
        #[cfg(windows)]
        folders.push(layout.base);
        #[cfg(target_os = "macos")]
        {
            folders.push(layout.base);
            files.push("/Library/LaunchDaemons/com.feoren.hangar-backup.agent.plist".into());
            files.push("/Library/LaunchAgents/com.feoren.hangar-backup.tray.plist".into());
        }
        #[cfg(target_os = "linux")]
        {
            folders.push("/var/lib/hangar-backup-agent".into());
            folders.push("/etc/systemd/system/hangar-backup-agent.service.d".into());
            files.push("/etc/systemd/system/hangar-backup-agent.service".into());
            files.push(
                "/etc/systemd/system/multi-user.target.wants/hangar-backup-agent.service".into(),
            );
        }
        assert_eq!(places.folders, folders);
        assert_eq!(places.files, files);
    }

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
    fn a_newer_installed_program_is_recognised_by_version_and_build() {
        assert!(version_key("0.10.0") > version_key("0.9.9-500"));
        assert!(version_key("0.2.0-8") > version_key("0.2.0-7"));
        assert!(version_key("0.2.0-1") > version_key("0.2.0"));
        assert_eq!(version_key("0.2"), None);
        // No answer is never newer than this build.
        assert!(installed_version(Path::new("no-such-program")) < version_key(VERSION));
    }

    #[test]
    fn a_program_is_known_by_its_first_bytes() {
        assert!(looks_like_program(Platform::Windows, b"MZ\x90\0"));
        assert!(!looks_like_program(Platform::Windows, b"<html>"));
        assert!(looks_like_program(
            Platform::Macos,
            &[0xcf, 0xfa, 0xed, 0xfe, 1]
        ));
        assert!(looks_like_program(
            Platform::Macos,
            &[0xca, 0xfe, 0xba, 0xbe, 0]
        ));
        assert!(!looks_like_program(Platform::Macos, b"MZ\x90\0"));
        assert!(!looks_like_program(Platform::Macos, b""));
    }

    #[test]
    fn an_icon_beside_the_program_is_taken_only_when_asked_for() {
        let dir = TempDir::new("system-beside");
        let base = dir.path().join("base");
        fs::create_dir_all(base.join("service")).unwrap();
        let layout = Layout {
            agent: base.join("service/agent"),
            tray: Some(base.join("tray")),
            data: base.join("data"),
            status: base.join("status"),
            base,
        };
        let own = dir.path().join("own");
        fs::write(&own, "MZ program").unwrap();
        fs::write(
            dir.path().join("tray"),
            "MZ dropped into the downloads folder",
        )
        .unwrap();
        assert_eq!(programs(&layout, &own, true).unwrap().len(), 2);
        assert_eq!(programs(&layout, &own, false).unwrap().len(), 1);
    }

    #[test]
    fn the_invite_behind_a_program_is_not_copied() {
        let dir = TempDir::new("system-tag");
        let (from, to) = (dir.path().join("source"), dir.path().join("target"));
        let mut content = b"MZ program bytes".to_vec();
        let invite = "https://nas.local:8480/invite#abc.0123";
        fs::write(&from, &content).unwrap();
        copy(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), content);
        content.extend(hangar_backup_protocol::tag(invite).unwrap());
        fs::write(&from, &content).unwrap();
        copy(&from, &to).unwrap();
        let copied = fs::read(&to).unwrap();
        assert_eq!(copied, b"MZ program bytes");
        assert!(!String::from_utf8_lossy(&copied).contains("invite"));
        // Through a program that is placed and replaced, as the installation does.
        let (result, _) = update(&dir, "");
        result.unwrap();
        assert_eq!(fs::read(dir.path().join("agent")).unwrap(), copied);
    }

    /// Answers every request with this status and body, until the test ends.
    async fn serve(status: &'static str, body: &'static [u8]) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut request = [0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let wanted = String::from_utf8_lossy(&request[..read]).into_owned();
                let ours = wanted.starts_with("GET /downloads/hangar-backup-tray-");
                let (status, body) = match ours {
                    true => (status, body),
                    false => ("404 Not Found", &b""[..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body).await;
            }
        });
        address
    }

    #[tokio::test]
    async fn the_icon_comes_from_the_server_or_not_at_all() {
        let dir = TempDir::new("system-icon");
        let to = dir.path().join("tray");
        let file = "hangar-backup-tray-windows-x86_64.exe";
        let timing = crate::Timing::default();
        let program = b"MZ the icon";
        let address = serve("200 OK", program).await;
        let api = Api::new(&address, None, None, timing).unwrap();
        let mut icon = download_program(&api, file, &to, Platform::Windows)
            .await
            .unwrap();
        assert_eq!(names(&dir), ["tray.new"]);
        icon.place().unwrap();
        assert_eq!(fs::read(&to).unwrap(), program);
        assert_eq!(names(&dir), ["tray"]);
        // What is no program, and what is not there, leaves nothing behind.
        let page = Api::new(&serve("200 OK", b"<html>").await, None, None, timing).unwrap();
        let error = download_program(&page, file, &dir.path().join("other"), Platform::Windows)
            .await
            .err()
            .unwrap();
        assert!(error.contains("not a program"), "{error}");
        let missing = Api::new(&serve("404 Not Found", b"").await, None, None, timing).unwrap();
        let error = download_program(&missing, file, &dir.path().join("other"), Platform::Windows)
            .await
            .err()
            .unwrap();
        assert!(error.contains("404"), "{error}");
        assert_eq!(names(&dir), ["tray"]);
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
        fs::write(layout.status.join("journal.json"), "{}").unwrap();
        assert!(remove(&layout, false, true).unwrap().is_empty());
        assert!(layout.data.join("token").exists());
        assert!(!layout.status.join("journal.json").exists());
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
