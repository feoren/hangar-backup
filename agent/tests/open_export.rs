//! `open-export` as somebody runs it, with the password through a pipe.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use hangar_backup_export::Sealer;

const PASSWORD: &str = "for the drawer at home";

fn open(file: &Path, folder: &Path, typed: &str) -> Output {
    let mut running = Command::new(env!("CARGO_BIN_EXE_hangar-backup-agent"))
        .arg("open-export")
        .args([file, folder])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It may end without asking.
    let _ = running.stdin.take().unwrap().write_all(typed.as_bytes());
    running.wait_with_output().unwrap()
}

fn folder(test: &str) -> PathBuf {
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/.tmp");
    let folder = Path::new(tests).join(format!("{test}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn the_command_writes_the_archive_and_never_says_the_password() {
    let folder = folder("open-export");
    let file = folder.join("me.hbexport");
    let mut sealer = Sealer::new(PASSWORD).unwrap();
    let mut sealed = sealer.seal(b"what is in the archive").unwrap();
    sealed.extend(sealer.finish().unwrap());
    std::fs::write(&file, sealed).unwrap();

    let said = |ran: &Output| {
        let said = [&ran.stdout[..], &ran.stderr[..]].concat();
        String::from_utf8(said).unwrap()
    };
    let wrong = open(&file, &folder, "something else\n");
    assert!(!wrong.status.success());
    assert!(!said(&wrong).contains("something else"), "{}", said(&wrong));
    assert!(!open(&file, &folder, "").status.success());
    let right = format!("{PASSWORD}\r\n");
    assert!(!open(&file, &folder.join("none"), &right).status.success());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

    let done = open(&file, &folder, &right);
    assert!(done.status.success(), "{}", said(&done));
    assert!(said(&done).contains("me.zip"));
    assert!(!said(&done).contains(PASSWORD));
    let zip = folder.join("me.zip");
    assert_eq!(std::fs::read(&zip).unwrap(), b"what is in the archive");

    std::fs::write(&zip, b"mine").unwrap();
    assert!(!open(&file, &folder, &right).status.success());
    assert_eq!(std::fs::read(&zip).unwrap(), b"mine");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A file that is whole as far as its head says, and takes long to look at.
fn slow() -> Vec<u8> {
    let mut file = b"HBEXPORT".to_vec();
    for number in [1, 256 * 1024, 16, 1_u32] {
        file.extend(number.to_be_bytes());
    }
    file.extend([7; 16 + 100]);
    file
}

/// Starts the command, asks it to end while its file has its name for the time being, and looks at
/// what is left.
fn stop_in_the_middle(folder: &Path) {
    let file = folder.join("slow.hbexport");
    std::fs::write(&file, slow()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_hangar-backup-agent"));
    command
        .arg("open-export")
        .args([&file, folder])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Ctrl+Break then goes to it alone.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x200);
    let mut running = command.spawn().unwrap();
    let mut typed = running.stdin.take().unwrap();
    typed.write_all(b"whatever it is\n").unwrap();
    let names = || {
        let there = std::fs::read_dir(folder).unwrap();
        there.map(|one| one.unwrap().file_name().into_string().unwrap())
    };
    let since = std::time::Instant::now();
    while !names().any(|name| name.ends_with(".part")) {
        assert!(since.elapsed().as_secs() < 30, "it never began");
        assert!(running.try_wait().unwrap().is_none(), "it ended too early");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    ask_to_end(running.id());
    let ended = running.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&ended.stderr);
    assert_eq!(ended.status.code(), Some(1), "{said}");
    assert!(said.contains("stopped"), "{said}");
    assert_eq!(names().collect::<Vec<_>>(), ["slow.hbexport"]);
}

#[cfg(unix)]
fn ask_to_end(process: u32) {
    let process = libc::pid_t::try_from(process).unwrap();
    // SAFETY: only numbers, and the process is not waited for yet, so it is still this one.
    assert_eq!(unsafe { libc::kill(process, libc::SIGINT) }, 0);
}

#[cfg(windows)]
fn ask_to_end(process: u32) {
    use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
    // SAFETY: only numbers; the group has just this process.
    assert_ne!(
        unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, process) },
        0
    );
}

#[cfg(unix)]
#[test]
fn a_command_that_is_stopped_leaves_nothing_behind() {
    let folder = folder("open-export-stopped");
    stop_in_the_middle(&folder);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Once more in a process of its own with a console nobody sees: only from the same one can another
/// process be asked to end, and tests may run without any.
#[cfg(windows)]
#[test]
fn a_command_that_is_stopped_leaves_nothing_behind() {
    use std::os::windows::process::CommandExt as _;
    const FOLDER: &str = "HANGAR_BACKUP_TEST_STOPPED";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Some(folder) = std::env::var_os(FOLDER) {
        return stop_in_the_middle(Path::new(&folder));
    }
    let folder = folder("open-export-stopped");
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["a_command_that_is_stopped_leaves_nothing_behind", "--exact"])
        .env(FOLDER, &folder)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .unwrap();
    let said = [&ran.stdout[..], &ran.stderr[..]].concat();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&said));
    std::fs::remove_dir_all(&folder).unwrap();
}
