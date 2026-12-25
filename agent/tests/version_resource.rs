//! The Windows program says what it is in its properties, which a signing service asks for.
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
