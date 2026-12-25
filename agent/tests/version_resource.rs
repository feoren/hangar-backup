//! The Windows program says what it is in its properties, which a signing service asks for, and has the
//! logo as its icon: the installer from the web interface is this program too.
#![cfg(all(windows, target_env = "msvc"))]

#[test]
fn the_program_carries_product_name_and_version() {
    let program = std::fs::read(env!("CARGO_BIN_EXE_hangar-backup-agent")).unwrap();
    let holds = |text: &str| {
        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        program.windows(wide.len()).any(|at| at == wide)
    };
    let version = format!(
        "{}.{}.{}.",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    for text in [
        "VS_VERSION_INFO",
        "ProductName",
        "Hangar Backup agent",
        &version,
    ] {
        assert!(holds(text), "{text}");
    }
}

#[test]
fn the_program_has_an_icon() {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::UI::Shell::ExtractIconExW;

    let program = std::path::Path::new(env!("CARGO_BIN_EXE_hangar-backup-agent"));
    let path: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let none = std::ptr::null_mut();
    // SAFETY: the path ends with a zero; index -1 asks for the number of icons and writes nothing.
    let count = unsafe { ExtractIconExW(path.as_ptr(), -1, none, none, 0) };
    assert_eq!(count, 1);
}
