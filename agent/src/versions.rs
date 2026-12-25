//! The page of the web interface that shows the earlier versions of one file or folder of this
//! device (ADR 0006). The agent hands out no old files itself; the browser asks, behind the admin's sign-in.

use std::fmt::Write as _;
use std::path::Path;

use hangar_backup_protocol::{validate_address, InviteError};

use crate::paths::{self, NameError};
use crate::status::Server;

#[derive(Debug, thiserror::Error)]
pub enum VersionsError {
    #[error("the address of the server is not usable: {0}")]
    Address(#[from] InviteError),
    #[error("{0}")]
    Path(#[from] NameError),
}

/// The address of that page. The name is not to be trusted: every byte of it that could mean
/// something in an address is encoded. Only `https`, and `http` to this computer itself. The server
/// comes from what the agent has stored, never from whoever asks.
pub fn address(server: &Server, path: &Path, folder: bool) -> Result<String, VersionsError> {
    validate_address(&server.address)?;
    // A folder is shown in the newest backup that has it.
    let page = if folder { "at" } else { "versions" };
    let mut address = format!(
        "{}/devices/{}/{page}?path=",
        server.address, server.device_id
    );
    for byte in paths::to_protocol(path)?.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            address.push(char::from(byte));
        } else {
            let _ = write!(address, "%{byte:02X}");
        }
    }
    Ok(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_change_the_address() {
        let server = |address: &str| Server {
            address: address.into(),
            device_id: 7,
        };
        let file = if cfg!(windows) {
            Path::new(r"C:\Users\me\a b&c=d#%\ü.txt")
        } else {
            Path::new("/home/me/a b&c=d#%/ü.txt")
        };
        let start = if cfg!(windows) {
            "C:/Users/me"
        } else {
            "/home/me"
        };
        assert_eq!(
            address(&server("https://nas.local:8480"), file, false).unwrap(),
            format!(
                "https://nas.local:8480/devices/7/versions?path={start}/a%20b%26c%3Dd%23%25/%C3%BC.txt"
            )
        );
        assert!(address(&server("http://127.0.0.1:8480"), file, false).is_ok());
        for bad in [
            "http://nas.local",
            "file:///c:/x",
            "https://a/b",
            "https://a b",
        ] {
            assert!(address(&server(bad), file, false).is_err(), "{bad}");
        }
        assert!(address(&server("https://a"), Path::new("relative"), false).is_err());
        // Nothing that looks like a switch is a path.
        assert!(address(&server("https://a"), Path::new("--versions"), true).is_err());
        let folder = address(&server("https://a"), file, true).unwrap();
        assert!(
            folder.starts_with("https://a/devices/7/at?path="),
            "{folder}"
        );
    }
}
