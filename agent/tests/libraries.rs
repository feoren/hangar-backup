//! An administrator starts the agent from wherever it lies, also from a folder with downloads.
#![cfg(windows)]

mod support;

use std::process::Command;

use support::TempDir;

#[test]
fn no_library_is_taken_from_the_folder_of_the_program() {
    let dir = TempDir::new("libraries");
    let agent = dir.path().join("agent.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_hangar-backup-agent"), &agent).unwrap();
    for name in [
        "vcruntime140",
        "vcruntime140_1",
        "msvcp140",
        "bcryptprimitives",
        "bcrypt",
        "crypt32",
        "userenv",
        "secur32",
        "ws2_32",
        "ntdll",
        "shell32",
        "advapi32",
        "ole32",
        "version",
        "cryptbase",
        "profapi",
        "api-ms-win-core-synch-l1-2-0",
    ] {
        std::fs::write(dir.path().join(format!("{name}.dll")), "no library").unwrap();
    }
    let run = Command::new(&agent).arg("--version").output().unwrap();
    assert!(run.status.success(), "{:?}", run.status);
    assert!(run.stdout.starts_with(b"hangar-backup-agent "));
}
