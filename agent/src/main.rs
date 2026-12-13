//! Hangar Backup agent. So far it only names its version; the order of work is in
//! `docs/wiki/pages/decisions/0002-roadmap.md`.

use std::process::ExitCode;

use hangar_backup_protocol::PROTOCOL_VERSION;

fn main() -> ExitCode {
    let version = env!("CARGO_PKG_VERSION");
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("hangar-backup-agent {version} (protocol {PROTOCOL_VERSION})");
        return ExitCode::SUCCESS;
    }
    eprintln!("hangar-backup-agent {version} cannot back up yet; only --version works so far.");
    ExitCode::FAILURE
}
