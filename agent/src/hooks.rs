//! The programs an admin of the device puts into the hook folder to run before and after a backup
//! (ADR 0006). The server only names them. Everything in the folder is checked like the access file
//! before a program starts, also what it could load from beside it, and what lies at its top is held
//! open while it runs, so what was looked at is what starts. Its output goes nowhere: it may name
//! files.

use crate::shared::Said;
use hangar_backup_protocol::reason;
use std::fs::{self, File};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use hangar_backup_protocol::agent::{BrowseEntry, CommandResult, MAX_BROWSE_ENTRIES};
use hangar_backup_protocol::is_hook_name;

use crate::access::{folder_weakness, protection, Weakness};
use crate::paths;

/// In the agent's own folder, made by the installation.
pub const FOLDER: &str = "hooks";
/// Then it is ended, with every program it started.
pub const LIMIT: Duration = Duration::from_secs(60 * 60);
/// How long the program after a backup still gets once the agent is told to end.
pub const LAST_CHANCE: Duration = Duration::from_secs(20);
/// How often it is looked whether the program has ended.
const LOOK: Duration = Duration::from_millis(100);
/// How long an ended program is waited for. One stuck in the system does not end.
pub const REAP: Duration = Duration::from_secs(3);
/// More than a folder of hooks ever holds, and what it needs beside them.
const MAX_HELD: usize = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum HookError {
    #[error("there is no such program in the hook folder")]
    Missing,
    #[error("it is not safe to run: {0}")]
    Unprotected(Weakness),
    #[error("it is not safe to run: {0} in the hook folder: {1}")]
    Beside(String, Weakness),
    #[error("{0} in the hook folder cannot be checked: {1}")]
    Unchecked(String, io::Error),
    #[error("the hook folder holds too much to be checked")]
    TooMany,
    #[error("the name of the job holds control characters")]
    Variable,
    #[error("it is not a program that can be run")]
    NotRunnable,
    #[error("it cannot be started: {0}")]
    Io(#[from] io::Error),
    #[error("it ended with {}", .0.map_or("a signal".to_owned(), |code| format!("exit code {code}")))]
    Exit(Option<i32>),
    #[error("it ran longer than allowed and was ended")]
    TooLong,
    #[error("it was ended")]
    Stopped,
}

/// A checked program. While this lives nobody can change the file it names.
struct Hook {
    path: PathBuf,
    _held: File,
}

/// Checks everything in the folder: a program loads libraries and scripts from beside it, and one
/// that was moved there keeps the rights it had before. Returns what lies at the top, held open.
fn check_beside(folder: &Path) -> Result<Vec<File>, HookError> {
    let mut held = Vec::new();
    let mut ahead = vec![(folder.to_owned(), String::new())];
    let mut seen = 0;
    while let Some((folder, below)) = ahead.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            seen += 1;
            if seen > MAX_HELD {
                return Err(HookError::TooMany);
            }
            let name = format!("{below}{}", entry.file_name().to_string_lossy());
            let unchecked = |error| HookError::Unchecked(name.clone(), error);
            let kind = entry.file_type().map_err(unchecked)?;
            if kind.is_symlink() {
                return Err(HookError::Beside(name, Weakness::Link));
            }
            let path = entry.path();
            let file = os::open(&path).map_err(|error| match error {
                HookError::Unprotected(weakness) => HookError::Beside(name.clone(), weakness),
                HookError::Io(error) => unchecked(error),
                other => other,
            })?;
            let weakness = match kind.is_dir() {
                true => folder_weakness(&path).map_err(unchecked)?,
                false => protection(&file).map_err(unchecked)?.err(),
            };
            if let Some(weakness) = weakness {
                return Err(HookError::Beside(name, weakness));
            }
            if kind.is_dir() {
                ahead.push((path, format!("{name}/")));
            }
            if below.is_empty() {
                held.push(file);
            }
        }
    }
    Ok(held)
}

/// The folders are where only the system, the administrators and this program's user decide.
fn check_folders(dir: &Path) -> Result<PathBuf, HookError> {
    let folder = dir.join(FOLDER);
    for folder in [dir, &folder] {
        let meta = fs::symlink_metadata(folder).map_err(missing)?;
        if meta.file_type().is_symlink() {
            return Err(HookError::Unprotected(Weakness::Link));
        }
        if let Some(weakness) = folder_weakness(folder).map_err(missing)? {
            return Err(HookError::Unprotected(weakness));
        }
    }
    Ok(folder)
}

fn missing(error: io::Error) -> HookError {
    match error.kind() {
        io::ErrorKind::NotFound => HookError::Missing,
        _ => error.into(),
    }
}

/// The program of this name in the checked folder.
fn open(folder: &Path, name: &str) -> Result<Hook, HookError> {
    if !is_hook_name(name) {
        return Err(HookError::Missing);
    }
    let path = folder.join(name);
    let held = os::open(&path)?;
    if !held.metadata()?.is_file() {
        return Err(HookError::NotRunnable);
    }
    if let Err(weakness) = protection(&held)? {
        return Err(HookError::Unprotected(weakness));
    }
    if !os::is_program(&path, &held)? {
        return Err(HookError::NotRunnable);
    }
    Ok(Hook { path, _held: held })
}

/// The folder first and then the programs that could be run now.
pub fn list(dir: &Path) -> CommandResult {
    let failed = |error: HookError| {
        let text = format!("The hook folder cannot be used: {error}.");
        Said::about(reason::HOOKS_UNUSABLE, error.to_string(), text).failed()
    };
    let folder = dir.join(FOLDER);
    let Ok(path) = paths::to_protocol(&folder) else {
        return failed(HookError::NotRunnable);
    };
    let entry = |path: String, is_folder| BrowseEntry {
        name: paths::file_name(&path).to_owned(),
        path,
        is_folder,
        size: None,
    };
    let mut entries = vec![entry(path.clone(), true)];
    let mut more = false;
    match check_folders(dir) {
        // Run by hand, nobody has made it yet.
        Err(HookError::Missing) => {}
        Err(error) => return failed(error),
        Ok(_) => {
            // Held until every program is looked at.
            let _beside = match check_beside(&folder) {
                Ok(held) => held,
                Err(error) => return failed(error),
            };
            let listed = match fs::read_dir(&folder) {
                Ok(listed) => listed,
                Err(error) => return failed(error.into()),
            };
            let mut names: Vec<String> = listed
                .flatten()
                .filter_map(|found| found.file_name().into_string().ok())
                .filter(|name| open(&folder, name).is_ok())
                .collect();
            names.sort();
            more = names.len() >= MAX_BROWSE_ENTRIES;
            names.truncate(MAX_BROWSE_ENTRIES - 1);
            entries.extend(
                names
                    .iter()
                    .map(|name| entry(paths::join(&path, name), false)),
            );
        }
    }
    CommandResult::Browsed { entries, more }
}

/// The protocol path of a program, for a warning about it.
pub fn path_of(dir: &Path, name: &str) -> String {
    let folder = paths::to_protocol(&dir.join(FOLDER)).unwrap_or_default();
    paths::join(&folder, name)
}

/// Runs the program with these variables until it ends, at most for `limit`, and not past `stop`.
/// Ending it early ends every program it started too.
pub async fn run(
    dir: &Path,
    name: &str,
    variables: &[(&str, &str)],
    limit: Duration,
    stop: impl Future<Output = ()>,
) -> Result<(), HookError> {
    if !is_hook_name(name) {
        return Err(HookError::Missing);
    }
    // The server names the job: nothing in it may break a line of whoever writes it somewhere.
    if variables
        .iter()
        .any(|(_, value)| value.chars().any(char::is_control))
    {
        return Err(HookError::Variable);
    }
    let folder = check_folders(dir)?;
    let hook = open(&folder, name)?;
    let _beside = check_beside(&folder)?;
    let mut command = os::command(&hook.path)?;
    command
        .current_dir(os::plain(&folder))
        .envs(variables.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut tree = Tree::start(command)?;
    let deadline = Instant::now() + limit;
    tokio::pin!(stop);
    loop {
        if let Some(status) = tree.try_wait()? {
            // What it leaves running was meant to.
            tree.os.release();
            return match status.success() {
                true => Ok(()),
                false => Err(HookError::Exit(status.code())),
            };
        }
        if Instant::now() >= deadline {
            return Err(HookError::TooLong);
        }
        tokio::select! {
            () = tokio::time::sleep(LOOK) => {}
            () = &mut stop => return Err(HookError::Stopped),
        }
    }
}

/// A running program and everything it starts. Dropped before it is over, all of it is ended.
struct Tree {
    /// `None` once it is over.
    child: Option<Child>,
    os: os::Group,
}

impl Tree {
    fn start(command: Command) -> io::Result<Self> {
        let (child, os) = os::spawn(command)?;
        Ok(Self {
            child: Some(child),
            os,
        })
    }

    /// The status once it is over.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = match &mut self.child {
            Some(child) => child.try_wait()?,
            None => None,
        };
        if status.is_some() {
            self.child = None;
        }
        Ok(status)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            self.os.end(&mut child);
            reap(child, REAP);
        }
    }
}

/// Waits for an ended program, at most `patience`; after that a thread of its own collects it when
/// it goes. `false` when it had not ended in time.
fn reap(mut child: Child, patience: Duration) -> bool {
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Without a thread it stays a dead entry until the agent ends.
    let _ = std::thread::Builder::new().spawn(move || child.wait());
    false
}

#[cfg(unix)]
mod os {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    use std::os::unix::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};

    use rustix::process::{kill_process_group, Pid, Signal};

    use super::{HookError, Weakness};

    pub fn open(path: &Path) -> Result<File, HookError> {
        let opened = OpenOptions::new()
            .read(true)
            // A pipe in its place must not hold up the run.
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path);
        opened.map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => HookError::Unprotected(Weakness::Link),
            _ => super::missing(error),
        })
    }

    pub fn is_program(_path: &Path, file: &File) -> io::Result<bool> {
        Ok(file.metadata()?.mode() & 0o111 != 0)
    }

    pub fn command(path: &Path) -> io::Result<Command> {
        Ok(Command::new(path))
    }

    pub fn plain(path: &Path) -> PathBuf {
        path.to_owned()
    }

    pub struct Group(Option<Pid>);

    pub fn spawn(mut command: Command) -> io::Result<(Child, Group)> {
        // A group of its own, which all it starts belongs to.
        let child = command.process_group(0).spawn()?;
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        Ok((child, Group(group)))
    }

    impl Group {
        /// Nothing ties them to the agent here.
        pub fn release(&self) {}

        pub fn end(&self, child: &mut Child) {
            if let Some(group) = self.0 {
                let _ = kill_process_group(group, Signal::KILL);
            }
            let _ = child.kill();
        }
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::OsString;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_SHARE_READ, READ_CONTROL,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows_sys::Win32::System::Threading::{
        OpenThread, ResumeThread, CREATE_NO_WINDOW, CREATE_SUSPENDED, THREAD_SUSPEND_RESUME,
    };

    use super::HookError;

    /// Shared for reading only: while it is open nobody can write, rename or delete the file.
    pub fn open(path: &Path) -> Result<File, HookError> {
        OpenOptions::new()
            .access_mode(FILE_READ_DATA | READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            // Also folders, which lie beside the programs.
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .map_err(super::missing)
    }

    fn extension(path: &Path) -> String {
        let extension = path.extension().and_then(|text| text.to_str());
        extension.unwrap_or_default().to_ascii_lowercase()
    }

    pub fn is_program(path: &Path, _file: &File) -> io::Result<bool> {
        Ok(matches!(extension(path).as_str(), "exe" | "ps1"))
    }

    /// Without `\\?\`, which PowerShell and a current folder do not take.
    pub fn plain(path: &Path) -> PathBuf {
        match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
            _ => path.to_owned(),
        }
    }

    /// From the system, not from the environment.
    fn powershell() -> io::Result<PathBuf> {
        let mut folder = [0_u16; 300];
        // SAFETY: the call writes at most the length of `folder` into it.
        let length = unsafe { GetSystemDirectoryW(folder.as_mut_ptr(), folder.len() as u32) };
        let text = folder
            .get(..length as usize)
            .filter(|text| !text.is_empty())
            .ok_or_else(io::Error::last_os_error)?;
        Ok(PathBuf::from(OsString::from_wide(text)).join(r"WindowsPowerShell\v1.0\powershell.exe"))
    }

    pub fn command(path: &Path) -> io::Result<Command> {
        if extension(path) != "ps1" {
            return Ok(Command::new(path));
        }
        let mut command = Command::new(powershell()?);
        // The folder is the administrators' own, so the policy for scripts from elsewhere does not
        // apply to it.
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(plain(path));
        Ok(command)
    }

    /// The job the program and all it starts belong to.
    pub struct Group(OwnedHandle);

    pub fn spawn(mut command: Command) -> io::Result<(Child, Group)> {
        // SAFETY: no attributes and no name.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle is new and owned by nobody else.
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let job = Group(job);
        // Also when the agent is ended by force and runs no code any more.
        job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        // Suspended: it must not start anything before it is in the job.
        let mut child = command
            .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
            .spawn()?;
        // SAFETY: both handles are open.
        let assigned =
            unsafe { AssignProcessToJobObject(job.0.as_raw_handle(), child.as_raw_handle()) };
        let started = match assigned {
            0 => Err(io::Error::last_os_error()),
            _ => resume(child.id()),
        };
        if let Err(error) = started {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok((child, job))
    }

    /// The standard library keeps no handle of the first thread, so it is looked up.
    fn resume(process: u32) -> io::Result<()> {
        // SAFETY: the call takes numbers only.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle is new and owned by nobody else.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..THREADENTRY32::default()
        };
        // SAFETY: the snapshot is open and `entry` names its own size.
        let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &raw mut entry) };
        let mut resumed = false;
        while found != 0 {
            if entry.th32OwnerProcessID == process {
                // SAFETY: the call takes numbers only.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: the handle is new and owned by nobody else.
                    let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                    // SAFETY: the handle is open and may resume.
                    resumed |= unsafe { ResumeThread(thread.as_raw_handle()) } != u32::MAX;
                }
            }
            // SAFETY: as for the first one.
            found = unsafe { Thread32Next(snapshot.as_raw_handle(), &raw mut entry) };
        }
        match resumed {
            true => Ok(()),
            false => Err(io::Error::other("the program could not be resumed")),
        }
    }

    impl Group {
        fn limit(&self, flags: u32) -> io::Result<()> {
            // SAFETY: an all-zero structure is a valid value of it.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = flags;
            // SAFETY: the job is open, and `limits` is the structure the class names, given with
            // its size.
            let set = unsafe {
                SetInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            match set {
                0 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        }

        /// From now on closing the job ends nothing.
        pub fn release(&self) {
            if let Err(error) = self.limit(0) {
                crate::log::log(format!(
                    "what a hook left running ends with its job: {error}"
                ));
            }
        }

        pub fn end(&self, child: &mut Child) {
            // SAFETY: the job is open.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
            let _ = child.kill();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::future::pending;

    use super::*;
    use crate::testutil::TempDir;

    /// The agent's folder with a hook folder, closed to others as an installation makes it.
    pub(crate) fn folder(temp: &TempDir) -> PathBuf {
        let dir = temp.path().join("agent");
        for path in [dir.clone(), dir.join(FOLDER)] {
            #[cfg(windows)]
            crate::real::make_folder(&path, "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;OW)")
                .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            }
        }
        dir
    }

    /// A program of this name that runs these lines; returns the name.
    pub(crate) fn script(dir: &Path, name: &str, windows: &str, unix: &str) -> String {
        let (name, text) = match cfg!(windows) {
            true => (format!("{name}.ps1"), windows.to_owned()),
            false => (
                format!("{name}.sh"),
                format!("#!/bin/sh\numask 077\n{unix}\n"),
            ),
        };
        let path = dir.join(FOLDER).join(&name);
        fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        name
    }

    const MINUTE: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn a_program_gets_the_variables_and_its_exit_code_counts() {
        let temp = TempDir::new("hooks-run");
        let dir = folder(&temp);
        let ok = script(
            &dir,
            "ok",
            "Set-Content -Path seen -Value $env:HANGAR_BACKUP_JOB -NoNewline; Write-Output x",
            "printf %s \"$HANGAR_BACKUP_JOB\" > seen; echo x",
        );
        let variables = [("HANGAR_BACKUP_JOB", "My \"files\" & more")];
        run(&dir, &ok, &variables, MINUTE, pending()).await.unwrap();
        let seen = fs::read_to_string(dir.join(FOLDER).join("seen")).unwrap();
        assert_eq!(seen, variables[0].1);
        let bad = script(&dir, "bad", "exit 3", "exit 3");
        let ended = run(&dir, &bad, &[], MINUTE, pending()).await;
        assert!(matches!(ended, Err(HookError::Exit(Some(3)))), "{ended:?}");
    }

    /// Also what the program started must be gone: it would write `late` a little later.
    #[tokio::test]
    async fn a_program_that_takes_too_long_is_ended_with_what_it_started() {
        let temp = TempDir::new("hooks-long");
        let dir = folder(&temp);
        let long = script(
            &dir,
            "long",
            "Start-Process -NoNewWindow powershell -ArgumentList '-NoProfile','-Command','Set-Content started 1; Start-Sleep 8; Set-Content late 1'; Start-Sleep 60",
            "sh -c 'echo > started; sleep 8; echo > late' & sleep 60",
        );
        let started = dir.join(FOLDER).join("started");
        let stop = async {
            while !started.exists() {
                tokio::time::sleep(LOOK).await;
            }
        };
        let ended = run(&dir, &long, &[], MINUTE, stop).await;
        assert!(matches!(ended, Err(HookError::Stopped)), "{ended:?}");
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert!(!dir.join(FOLDER).join("late").exists());
        let ended = run(&dir, &long, &[], Duration::from_millis(100), pending()).await;
        assert!(matches!(ended, Err(HookError::TooLong)), "{ended:?}");
    }

    #[tokio::test]
    async fn only_a_safe_program_in_the_folder_runs() {
        let temp = TempDir::new("hooks-safe");
        let dir = folder(&temp);
        let good = script(&dir, "good", "exit 0", "exit 0");
        let notes = dir.join(FOLDER).join("notes.txt");
        crate::access::write_private(&notes, b"no program").unwrap();
        for name in ["absent.ps1", "../access.json", "a b", ""] {
            let ended = run(&dir, name, &[], MINUTE, pending()).await;
            assert!(
                matches!(ended, Err(HookError::Missing)),
                "{name}: {ended:?}"
            );
        }
        let ended = run(&dir, "notes.txt", &[], MINUTE, pending()).await;
        assert!(matches!(ended, Err(HookError::NotRunnable)), "{ended:?}");
        let CommandResult::Browsed { entries, more } = list(&dir) else {
            panic!("not listed");
        };
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, [FOLDER, good.as_str()]);
        assert!(entries[0].is_folder && !entries[1].is_folder && !more);
        // Somebody else may change the file: it is not run.
        let path = dir.join(FOLDER).join(&good);
        #[cfg(windows)]
        assert!(Command::new("icacls")
            .arg(&path)
            .args(["/grant", "*S-1-1-0:(M)"])
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o722)).unwrap();
        }
        let ended = run(&dir, &good, &[], MINUTE, pending()).await;
        assert!(
            matches!(ended, Err(HookError::Unprotected(Weakness::Writable))),
            "{ended:?}"
        );
    }

    /// A process stuck in a read of a dead drive does not end when it is told to.
    #[test]
    fn a_program_that_does_not_end_does_not_hold_the_agent() {
        let mut command = match cfg!(windows) {
            true => Command::new("ping"),
            false => Command::new("sleep"),
        };
        command.args(if cfg!(windows) {
            &["-n", "6", "127.0.0.1"][..]
        } else {
            &["5"][..]
        });
        let child = command.stdout(Stdio::null()).spawn().unwrap();
        let begun = Instant::now();
        assert!(!reap(child, Duration::from_millis(200)));
        assert!(begun.elapsed() < Duration::from_secs(3));
    }

    /// The agent is ended by force: Windows ends what it had started. A program that ended by itself
    /// may leave something running.
    #[cfg(windows)]
    #[tokio::test]
    async fn what_a_program_started_ends_with_the_agent_but_not_with_the_program() {
        let temp = TempDir::new("hooks-job");
        let dir = folder(&temp);
        let late = |name: &str| dir.join(FOLDER).join(name);
        let start = |name: &str, rest: &str| {
            let text = format!(
                "Start-Process -NoNewWindow powershell -ArgumentList '-NoProfile','-Command',\
                 'Set-Content {name}-started 1; Start-Sleep 6; Set-Content {name} 1'\n\
                 while (-not (Test-Path {name}-started)) {{ Start-Sleep -Milliseconds 50 }}\n{rest}"
            );
            script(&dir, name, &text, "")
        };
        let ends = start("left", "exit 0");
        run(&dir, &ends, &[], MINUTE, pending()).await.unwrap();
        let stays = start("gone", "Start-Sleep 60");
        let hook = dir.join(FOLDER).join(&stays);
        let mut command = os::command(&hook).unwrap();
        command.current_dir(os::plain(&dir.join(FOLDER)));
        let (mut child, group) = os::spawn(command).unwrap();
        while !late("gone-started").exists() {
            tokio::time::sleep(LOOK).await;
        }
        // As when the agent's process is gone: its handle of the job closes.
        drop(group);
        tokio::time::sleep(Duration::from_secs(8)).await;
        assert!(child.try_wait().unwrap().is_some());
        assert!(!late("gone").exists());
        assert!(late("left").exists());
    }

    #[tokio::test]
    async fn a_job_name_with_control_characters_reaches_no_program() {
        let temp = TempDir::new("hooks-control");
        let dir = folder(&temp);
        let good = script(&dir, "good", "exit 0", "exit 0");
        for name in ["a\nb", "a\u{1b}[2J", "a\u{0}"] {
            let variables = [("HANGAR_BACKUP_JOB", name)];
            let ended = run(&dir, &good, &variables, MINUTE, pending()).await;
            assert!(matches!(ended, Err(HookError::Variable)), "{ended:?}");
        }
    }

    /// Somebody else may change it from now on.
    fn weaken(path: &Path) {
        #[cfg(windows)]
        assert!(Command::new("icacls")
            .arg(path)
            .args(["/grant", "*S-1-1-0:(M)"])
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(path, fs::Permissions::from_mode(0o722)).unwrap();
        }
    }

    /// A program loads what lies beside it: a library or a script that was moved there keeps the
    /// rights it had before.
    #[tokio::test]
    async fn nothing_in_the_folder_may_be_changed_by_others() {
        for unsafe_one in ["lib.ps1", "lib/helper.dll"] {
            let temp = TempDir::new("hooks-beside");
            let dir = folder(&temp);
            let good = script(&dir, "good", "exit 0", "exit 0");
            let path = dir.join(FOLDER).join(unsafe_one);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "loaded by the program").unwrap();
            // Whatever the umask of who runs the tests.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                for (path, mode) in [(path.parent().unwrap(), 0o700), (&path, 0o600)] {
                    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
                }
            }
            run(&dir, &good, &[], MINUTE, pending()).await.unwrap();
            weaken(&path);
            let ended = run(&dir, &good, &[], MINUTE, pending()).await;
            let message = ended.unwrap_err().to_string();
            assert!(message.contains(unsafe_one), "{message}");
            let CommandResult::Failed { message, .. } = list(&dir) else {
                panic!("still listed");
            };
            assert!(message.contains(unsafe_one), "{message}");
        }
    }

    /// While the program runs, nobody can put something else where it looks for its libraries.
    #[cfg(windows)]
    #[tokio::test]
    async fn what_lies_beside_the_program_is_held_while_it_runs() {
        let temp = TempDir::new("hooks-held");
        let dir = folder(&temp);
        let long = script(
            &dir,
            "long",
            "Set-Content -Path $env:MARK -Value 1; Start-Sleep 60",
            "",
        );
        let library = dir.join(FOLDER).join("lib.ps1");
        fs::write(&library, "held").unwrap();
        let started = temp.path().join("started");
        let mark = started
            .to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned();
        let stop = async {
            while !started.exists() {
                tokio::time::sleep(LOOK).await;
            }
            assert!(fs::write(&library, "exchanged").is_err());
            assert!(fs::remove_file(&library).is_err());
        };
        let ended = run(&dir, &long, &[("MARK", &mark)], MINUTE, stop).await;
        assert!(matches!(ended, Err(HookError::Stopped)), "{ended:?}");
        fs::write(&library, "free again").unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_is_not_a_program() {
        let temp = TempDir::new("hooks-link");
        let dir = folder(&temp);
        let target = script(&dir, "target", "", "exit 0");
        std::os::unix::fs::symlink(dir.join(FOLDER).join(target), dir.join(FOLDER).join("link"))
            .unwrap();
        let ended = run(&dir, "link", &[], MINUTE, pending()).await;
        assert!(
            matches!(ended, Err(HookError::Unprotected(Weakness::Link))),
            "{ended:?}"
        );
    }
}
