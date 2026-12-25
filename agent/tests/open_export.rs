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
