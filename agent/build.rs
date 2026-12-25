//! The public keys of the releases are built in (`HANGAR_BACKUP_UPDATE_KEY`, 32 bytes of Ed25519 in
//! hex, more than one separated by commas: a spare one replaces the first when that is lost or
//! stolen). Without any the agent does not replace itself; a value that is none stops the build.

#[path = "../crates/hangar-backup-protocol/build_info.rs"]
mod build_info;

const KEY: &str = "HANGAR_BACKUP_UPDATE_KEY";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../crates/hangar-backup-protocol/build_info.rs");
    println!("cargo:rerun-if-changed=../crates/hangar-backup-protocol/program.ico");
    build_info::link_resources("hangar-backup-agent", "Hangar Backup agent");
    println!("cargo:rerun-if-env-changed={KEY}");
    let given = std::env::var_os(KEY).unwrap_or_default();
    // Empty is unset: that is how a workflow passes a value nobody has put down.
    if given.is_empty() {
        return;
    }
    let is_key =
        |key: &&str| key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let keys: Vec<&str> = given
        .to_str()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .collect();
    match keys.iter().all(is_key) {
        true => println!(
            "cargo:rustc-env=HANGAR_BACKUP_UPDATE_KEY_CHECKED={}",
            keys.join(",")
        ),
        false => {
            println!("cargo:warning={KEY} is not 64 lower case hex digits, or several of them with commas");
            std::process::exit(1);
        }
    }
}
