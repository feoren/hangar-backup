//! A Windows service that runs as the system. Everything lies below `Program Files`, where no user
//! can make a folder before the installation does.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_DOES_NOT_EXIST,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegSetKeyValueW, HKEY_LOCAL_MACHINE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken, WaitForSingleObject,
    INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_Windows, SHGetKnownFolderPath, ShellExecuteExW,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetShellWindow, GetWindowThreadProcessId, SW_SHOWNORMAL,
};

use super::{failed, menu, Layout, SystemError};
use crate::{log::log, real, ServiceError};

const NAME: &str = "HangarBackupAgent";
const TITLE: &str = "Hangar Backup Agent";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Hangar Backup";
const STOP_LIMIT: Duration = Duration::from_secs(60);

/// Owned by the administrators, who alone may change anything besides the system. Who made a file
/// gets no rights by that: an administrator's programs without elevation have the same user.
const PUBLIC: &str =
    "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)(A;OICI;0x1200a9;;;BU)";
const SECRET: &str = "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)";

fn refused(error: windows_service::Error) -> SystemError {
    match error {
        windows_service::Error::Winapi(error) if is(&error, ERROR_ACCESS_DENIED) => {
            SystemError::NotAdmin
        }
        windows_service::Error::Winapi(source) => failed("the service")(source),
        other => SystemError::System(other.to_string()),
    }
}

fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error().map(i32::cast_unsigned) == Some(code)
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// From the system and not from the environment, which a user can change for programs that an
/// administrator starts.
fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    let mut found = ptr::null_mut();
    // SAFETY: the id outlives the call, and the call writes the address of a string into `found`.
    let result = unsafe { SHGetKnownFolderPath(id, 0, ptr::null_mut(), &raw mut found) };
    let path = if result == 0 && !found.is_null() {
        let mut length = 0;
        // SAFETY: the system ends the string with a zero, and nothing is read behind that.
        while unsafe { *found.add(length) } != 0 {
            length += 1;
        }
        // SAFETY: `length` units were just read, and the string is freed only below.
        let text = unsafe { std::slice::from_raw_parts(found, length) };
        Ok(PathBuf::from(OsString::from_wide(text)))
    } else {
        Err(io::Error::other(
            "the system does not name one of its folders",
        ))
    };
    // SAFETY: the system allocated it, or it is null, and nothing uses it any more.
    unsafe { CoTaskMemFree(found.cast()) };
    path
}

pub fn layout() -> Result<Layout, SystemError> {
    let base = known_folder(&FOLDERID_ProgramFiles)
        .map_err(failed("Program Files"))?
        .join("Hangar Backup");
    Ok(Layout {
        // Who may read a program can keep the system from starting it.
        agent: base.join("service").join("hangar-backup-agent.exe"),
        tray: Some(base.join("hangar-backup-tray.exe")),
        data: base.join("data"),
        status: base.join("status"),
        base,
    })
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager, SystemError> {
    ServiceManager::local_computer(None::<&str>, access).map_err(refused)
}

pub fn check_admin() -> Result<(), SystemError> {
    manager(ServiceManagerAccess::CREATE_SERVICE).map(drop)
}

/// Starts this program again with administrator rights and `argument`, waits for it to end and
/// returns its exit code. Windows asks the user first (UAC).
pub fn run_elevated(argument: &str) -> Result<u32, SystemError> {
    let program = std::env::current_exe().map_err(failed("this program"))?;
    let (verb, file, parameters) = (wide("runas"), wide(program), wide(argument));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: `info` is filled in as the call needs, and all three strings end with a zero and outlive
    // the call.
    if unsafe { ShellExecuteExW(&raw mut info) } == 0 {
        let error = io::Error::last_os_error();
        return Err(match is(&error, ERROR_CANCELLED) {
            true => SystemError::ElevationDeclined,
            false => failed("the administrator rights")(error),
        });
    }
    if info.hProcess.is_null() {
        return Err(SystemError::System(
            "Windows did not hand over the installer to wait for".into(),
        ));
    }
    // SAFETY: the call returned the handle of the new process, which nobody else closes.
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    // SAFETY: the process handle is valid for the call.
    unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
    let mut code = 0;
    // SAFETY: the handle is valid, and `code` outlives the call.
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &raw mut code) } == 0 {
        return Err(failed("the installer")(io::Error::last_os_error()));
    }
    Ok(code)
}

fn installed(access: ServiceAccess) -> Result<Option<Service>, SystemError> {
    match manager(ServiceManagerAccess::CONNECT)?.open_service(NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(windows_service::Error::Winapi(error)) if is(&error, ERROR_SERVICE_DOES_NOT_EXIST) => {
            Ok(None)
        }
        Err(error) => Err(refused(error)),
    }
}

/// Waits until the service is in this state. `false` when it takes too long.
fn reaches(service: &Service, state: ServiceState, limit: Duration) -> Result<bool, SystemError> {
    let begin = Instant::now();
    loop {
        if service.query_status().map_err(refused)?.current_state == state {
            return Ok(true);
        }
        if begin.elapsed() > limit {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn stop() -> Result<(), SystemError> {
    let access = ServiceAccess::STOP | ServiceAccess::QUERY_STATUS;
    let Some(service) = installed(access)? else {
        return Ok(());
    };
    let state = service.query_status().map_err(refused)?.current_state;
    if state != ServiceState::Stopped {
        // It may have stopped by itself in this moment; the state below tells.
        let _ = service.stop();
        if !reaches(&service, ServiceState::Stopped, STOP_LIMIT)? {
            return Err(SystemError::System("the service does not stop".into()));
        }
    }
    Ok(())
}

pub fn make_folders(layout: &Layout) -> Result<(), SystemError> {
    let service = layout.agent.parent().unwrap_or(&layout.base);
    let hooks = layout.data.join(crate::hooks::FOLDER);
    for (folder, rules) in [
        (layout.base.as_path(), PUBLIC),
        (&layout.status, PUBLIC),
        (&layout.data, SECRET),
        (&hooks, SECRET),
        (service, SECRET),
    ] {
        let made = match real::make_folder(folder, rules) {
            // Whoever made it: from now on these rules hold.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                real::set_rules(folder, rules)
            }
            made => made,
        };
        made.map_err(failed(folder.display().to_string()))?;
    }
    Ok(())
}

/// The folder has given it its rules.
pub fn own(_program: &File) -> io::Result<()> {
    Ok(())
}

pub fn register(layout: &Layout) -> Result<(), SystemError> {
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: TITLE.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: layout.agent.clone(),
        launch_arguments: vec!["service".into()],
        dependencies: Vec::new(),
        // The system itself: it backs up the files of every user.
        account_name: None,
        account_password: None,
    };
    let access = ServiceAccess::CHANGE_CONFIG | ServiceAccess::START;
    let service = match installed(access)? {
        Some(service) => {
            service.change_config(&info).map_err(refused)?;
            service
        }
        None => manager(ServiceManagerAccess::CREATE_SERVICE)?
            .create_service(&info, access)
            .map_err(refused)?,
    };
    let again = ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(60),
    };
    service
        .set_description("Backs up this computer to your own Hangar Backup server.")
        .and_then(|()| service.set_delayed_auto_start(true))
        .and_then(|()| {
            service.update_failure_actions(ServiceFailureActions {
                reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
                reboot_msg: None,
                command: None,
                actions: Some(vec![again; 3]),
            })
        })
        // Also when it ends with an error and not only when it crashes.
        .and_then(|()| service.set_failure_actions_on_non_crash_failures(true))
        .map_err(refused)?;
    if let Some(tray) = layout.tray.as_ref().filter(|tray| tray.exists()) {
        start_with_windows(tray).map_err(failed("the icon beside the clock"))?;
        // The backups need no entry in a menu.
        let added = menu::add_all(HKEY_LOCAL_MACHINE, MENU_KEYS, tray, menu::label());
        if let Err(error) = added {
            log(format!("the entry in the Explorer's menu: {error}"));
        }
    }
    Ok(())
}

const MENU_KEYS: [&str; 2] = [menu::KEY, menu::FOLDER_KEY];

/// An agent that replaced itself brings the entries of the Explorer's menu up to date: nobody
/// installs again after an update.
fn refresh_menu(layout: &Layout) {
    let Some(tray) = layout.tray.as_ref().filter(|tray| tray.exists()) else {
        return;
    };
    if let Err(error) = menu::refresh(HKEY_LOCAL_MACHINE, MENU_KEYS, tray) {
        log(format!("the entry in the Explorer's menu: {error}"));
    }
}

/// The icon starts for everybody who signs in.
fn start_with_windows(program: &Path) -> io::Result<()> {
    let command = wide(format!("\"{}\"", program.display()));
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let size = u32::try_from(command.len() * 2).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: all three strings end with a zero and outlive the call, and `size` is the length of
    // the last one in bytes.
    let set = unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            command.as_ptr().cast(),
            size,
        )
    };
    match set {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code.cast_signed())),
    }
}

/// Shows the icon now; the registry does it only when somebody signs in the next time. Through the
/// desktop, so that it runs as whoever is signed in and not with the rights of the installation.
/// Where there is no such desktop, as over SSH, it waits for that next time.
pub fn show_icon(layout: &Layout) -> io::Result<()> {
    let Some(tray) = layout.tray.as_ref().filter(|tray| tray.exists()) else {
        return Ok(());
    };
    if !plain_desktop()? {
        return Ok(());
    }
    let desktop = known_folder(&FOLDERID_Windows)?.join("explorer.exe");
    std::process::Command::new(desktop).arg(tray).spawn()?;
    Ok(())
}

/// Whether this process runs elevated, by its token.
pub fn is_elevated() -> bool {
    let mut token = ptr::null_mut();
    // SAFETY: the pseudo handle of this process needs no closing, and `token` outlives the call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) } == 0 {
        return false;
    }
    // SAFETY: the handle is valid and nobody else closes it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    elevated(&token).unwrap_or(false)
}

fn elevated(token: &OwnedHandle) -> io::Result<bool> {
    let mut elevation = TOKEN_ELEVATION::default();
    let (size, mut written) = (size_of::<TOKEN_ELEVATION>() as u32, 0);
    // SAFETY: the token is open, and `elevation` has the `size` bytes that the call may write.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&raw mut elevation).cast(),
            size,
            &raw mut written,
        )
    };
    match read {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(elevation.TokenIsElevated != 0),
    }
}

/// Whether a desktop runs in this session that has no rights of an administrator. Without one,
/// `explorer.exe` would start the icon with the rights of this program.
fn plain_desktop() -> io::Result<bool> {
    let mut process = 0;
    // SAFETY: the call has no conditions; without a desktop the window is null.
    let window = unsafe { GetShellWindow() };
    // SAFETY: `process` outlives the call. A null or closed window gives 0 and no process.
    if unsafe { GetWindowThreadProcessId(window, &raw mut process) } == 0 {
        return Ok(false);
    }
    // SAFETY: the call takes no memory, and the handle is checked and owned right away.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is valid and nobody else closes it.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut token = ptr::null_mut();
    // SAFETY: the process is open, and `token` outlives the call.
    if unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is valid and nobody else closes it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    elevated(&token).map(|elevated| !elevated)
}

pub fn start(layout: &Layout) -> Result<(), SystemError> {
    let access = ServiceAccess::START | ServiceAccess::QUERY_STATUS;
    let service = installed(access)?.ok_or(SystemError::NotInstalled)?;
    match service.start::<&str>(&[]) {
        // A recovery action of the service before was faster; the program there is the new one.
        Err(windows_service::Error::Winapi(error)) if is(&error, ERROR_SERVICE_ALREADY_RUNNING) => {
        }
        started => started.map_err(refused)?,
    }
    let started = reaches(&service, ServiceState::Running, Duration::from_secs(30))?;
    // A service that ends at once has started all the same.
    std::thread::sleep(Duration::from_secs(2));
    match started && reaches(&service, ServiceState::Running, Duration::ZERO)? {
        true => Ok(()),
        false => Err(SystemError::NotRunning(layout.log().display().to_string())),
    }
}

/// `false` when there was no service.
pub fn unregister() -> Result<bool, SystemError> {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    // SAFETY: both strings end with a zero and outlive the call. That there is no such value is
    // fine.
    unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr()) };
    for key in MENU_KEYS {
        if let Err(error) = menu::remove(HKEY_LOCAL_MACHINE, key) {
            log(format!("the entry in the Explorer's menu: {error}"));
        }
    }
    let service = installed(ServiceAccess::DELETE)?;
    if let Some(service) = &service {
        service.delete().map_err(refused)?;
    }
    Ok(service.is_some())
}

define_windows_service!(service_entry, service_main);

pub fn serve(_layout: &Layout) -> Result<(), SystemError> {
    service_dispatcher::start(NAME, service_entry).map_err(|_| {
        SystemError::System("only Windows starts the service; use `install` or `run`".into())
    })
}

/// There is no terminal: everything goes to the log.
fn service_main(_arguments: Vec<OsString>) {
    let Ok(layout) = layout() else {
        return;
    };
    crate::log::to_file(&layout.log());
    refresh_menu(&layout);
    if let Err(error) = run_service(&layout) {
        log(format!("the service ended: {error}"));
    }
}

fn run_service(layout: &Layout) -> Result<(), SystemError> {
    let (stop, stopped) = oneshot::channel::<()>();
    let stop = Arc::new(Mutex::new(Some(stop)));
    let handler = move |control| match control {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let sender = stop.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(sender) = sender {
                let _ = sender.send(());
            }
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let status = service_control_handler::register(NAME, handler).map_err(refused)?;
    let tell = |state, exit_code| {
        let accepted = match state {
            ServiceState::Running => ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            _ => ServiceControlAccept::empty(),
        };
        status
            .set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: accepted,
                exit_code,
                checkpoint: 0,
                wait_hint: Duration::ZERO,
                process_id: None,
            })
            .map_err(refused)
    };
    tell(ServiceState::Running, ServiceExitCode::NO_ERROR)?;
    log(format!(
        "version {} starts",
        hangar_backup_protocol::VERSION
    ));
    let ended = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(ServiceError::from)
        .and_then(|runtime| {
            let result = runtime.block_on(crate::run_for_system(&layout.settings(), async {
                let _ = stopped.await;
            }));
            // A thread stuck in a read of a dead drive must not keep the service from ending.
            runtime.shutdown_timeout(crate::RUNTIME_GRACE);
            result
        });
    // With an error the recovery actions of `register` start the service again.
    let exit_code = match &ended {
        Ok(()) => ServiceExitCode::NO_ERROR,
        Err(_) => ServiceExitCode::ServiceSpecific(1),
    };
    match &ended {
        Ok(()) => log("stopped".into()),
        Err(error) => log(format!("stopped: {error}")),
    }
    tell(ServiceState::Stopped, exit_code)
}
