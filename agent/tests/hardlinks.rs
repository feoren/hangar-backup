//! What this Windows lets a user do who may only read a file: give it another name, with the call
//! below `CreateHardLinkW` and with that one. A restore must hold up either way, see
//! `replacing_a_name_does_not_write_into_the_other_names_of_its_file` in `hostile.rs`; this says
//! how easily somebody can set such a trap on the system the tests run on.

#![cfg(windows)]

mod support;

use std::ffi::c_void;
use std::fs;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, RawHandle};
use std::path::Path;
use std::process::Command;

use support::TempDir;

const FILE_READ_ATTRIBUTES: u32 = 0x80;
const GENERIC_READ: u32 = 0x8000_0000;
const FILE_LINK_INFORMATION_CLASS: i32 = 11;
/// Room for the name, in UTF-16 units.
const NAME: usize = 1024;

#[repr(C)]
struct FileLinkInformation {
    replace_if_exists: u32,
    root_directory: *mut c_void,
    file_name_length: u32,
    file_name: [u16; NAME],
}

#[repr(C)]
struct IoStatusBlock {
    status: isize,
    information: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtSetInformationFile(
        file: RawHandle,
        status_block: *mut IoStatusBlock,
        information: *const c_void,
        length: u32,
        class: i32,
    ) -> i32;
}

/// `NtSetInformationFile(FileLinkInformation)` on a handle with `access` and no more; the status.
fn link_by_handle(victim: &Path, name: &Path, access: u32) -> Result<i32, std::io::Error> {
    let file = fs::OpenOptions::new().access_mode(access).open(victim)?;
    let plain = name.to_str().unwrap().trim_start_matches(r"\\?\");
    let full = format!(r"\??\{}", plain.replace('/', r"\"));
    let wide: Vec<u16> = std::ffi::OsStr::new(&full).encode_wide().collect();
    let mut information = FileLinkInformation {
        replace_if_exists: 0,
        root_directory: std::ptr::null_mut(),
        file_name_length: u32::try_from(wide.len() * 2).unwrap(),
        file_name: [0; NAME],
    };
    information.file_name[..wide.len()].copy_from_slice(&wide);
    let mut status_block = IoStatusBlock {
        status: 0,
        information: 0,
    };
    // SAFETY: the handle lives as long as `file`, both structures are laid out as ntdll expects
    // them, and the length is that of the first one, which holds the whole name.
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status_block,
            (&raw const information).cast(),
            u32::try_from(size_of::<FileLinkInformation>()).unwrap(),
            FILE_LINK_INFORMATION_CLASS,
        )
    };
    Ok(status)
}

/// A file this user may read and nothing else: not even change its rules as its owner.
fn read_only_for_me(path: &Path) {
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap(),
        std::env::var("USERNAME").unwrap()
    );
    fs::write(path, b"theirs").unwrap();
    let done = Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r", "*S-1-3-4:(R)"])
        .arg(format!("{user}:(R)"))
        .output()
        .unwrap();
    assert!(done.status.success());
}

#[test]
fn a_new_name_for_a_file_one_may_only_read_gives_no_way_to_change_it() {
    let dir = TempDir::new("hardlink");
    let victim = dir.path().join("victim");
    read_only_for_me(&victim);
    let written = fs::OpenOptions::new().write(true).open(&victim);
    assert!(written.is_err(), "these tests run with too many rights");

    for (what, access) in [
        ("FILE_READ_ATTRIBUTES", FILE_READ_ATTRIBUTES),
        ("GENERIC_READ", GENERIC_READ),
    ] {
        let name = dir.path().join(format!("by-{what}"));
        let status = link_by_handle(&victim, &name, access).unwrap();
        eprintln!("MEASURED: NtSetInformationFile with {what}: {status:#010x}");
        assert_eq!(status == 0, name.exists(), "{what}");
        if status == 0 {
            assert!(fs::write(&name, b"mine").is_err(), "written through {what}");
            fs::remove_file(&name).unwrap();
        }
    }
    let name = dir.path().join("by-CreateHardLinkW");
    let made = fs::hard_link(&victim, &name);
    eprintln!("MEASURED: CreateHardLinkW: {made:?}");
    if made.is_ok() {
        assert!(fs::write(&name, b"mine").is_err());
        fs::remove_file(&name).unwrap();
    }
    assert_eq!(fs::read(&victim).unwrap(), b"theirs");
    let _ = fs::remove_file(&victim);
}
