//! `connect`: turns an invite into a device token and keeps it.

use hangar_backup_protocol::agent::EnrollRequest;
use hangar_backup_protocol::{Invite, InviteError};

use crate::access::{Access, AccessError, Weakness};
use crate::api::{Api, ApiError};
use crate::log::log;
use crate::place::holds_other_files;
use crate::service::other_files;
use crate::{device, Settings};

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("{0}")]
    Invite(#[from] InviteError),
    #[error("this device is already connected; use --replace to connect it again (the old device stays on the server until it is deleted there)")]
    AlreadyConnected,
    #[error("the name must have 1 to 100 characters and no control characters")]
    Name,
    #[error("the server refused the invite: it is wrong, used or older than an hour")]
    Refused,
    #[error("{0}")]
    Api(ApiError),
    /// Before the invite is used. There is no access file yet, so this is about the folder.
    #[error(
        "the folder for the agent is not safe: {0}; let only the system and the administrators change it and the one it lies in, or choose another folder, then connect again"
    )]
    Folder(Weakness),
    #[error("{0}")]
    Prepare(AccessError),
    #[error("the device is enrolled on the server, but its access could not be kept: {0}")]
    Access(#[from] AccessError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connected {
    pub device_id: i64,
    pub address: String,
}

/// What can be told without asking the server.
pub fn check(invite: &str, name: Option<&str>) -> Result<(Invite, String), ConnectError> {
    let invite = invite.parse()?;
    let name = match name {
        Some(name) => name.trim().to_owned(),
        None => device::host_name().chars().take(100).collect(),
    };
    if !(1..=100).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(ConnectError::Name);
    }
    Ok((invite, name))
}

/// Enrolls with the invite and saves the access in `settings.dir`. An existing access is only
/// replaced with `replace`; that is checked before the invite, which works only once, is used.
pub async fn connect(
    settings: &Settings,
    invite: &str,
    name: Option<&str>,
    replace: bool,
) -> Result<Connected, ConnectError> {
    let (invite, name) = check(invite, name)?;
    if !replace && Access::exists(&settings.dir) {
        return Err(ConnectError::AlreadyConnected);
    }
    let api = Api::new(&invite.address, invite.fingerprint, None, settings.timing)
        .map_err(ConnectError::Api)?;
    // The invite works only once: a folder `run` would refuse must not use it up.
    Access::prepare(&settings.dir).map_err(|error| match error {
        AccessError::Unprotected(weakness) => ConnectError::Folder(weakness),
        other => ConnectError::Prepare(other),
    })?;
    if holds_other_files(&settings.dir) {
        log(other_files(&settings.dir));
    }
    let response = api
        .enroll(&EnrollRequest {
            code: invite.code,
            name,
            platform: device::platform(),
            os_version: device::os_version().chars().take(100).collect(),
            agent_version: hangar_backup_protocol::VERSION.to_owned(),
        })
        .await
        .map_err(|error| match error.status() {
            Some(403) => ConnectError::Refused,
            _ => ConnectError::Api(error),
        })?;
    Access {
        address: invite.address.clone(),
        fingerprint: invite.fingerprint,
        device_id: response.device_id,
        token: response.token,
    }
    .save(&settings.dir)?;
    Ok(Connected {
        device_id: response.device_id,
        address: invite.address,
    })
}
