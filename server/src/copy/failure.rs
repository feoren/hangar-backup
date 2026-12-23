//! Why a round of the second copy ends early.

use std::io;

use hangar_backup_protocol::watch::CopyError;

use crate::store::copying::Inside;
use crate::store::folder::NotReal;
use crate::store::StoreError;

/// Why the copy does not go on. `cause` is for the log: no secret, no path.
#[derive(Debug)]
pub struct Failure {
    pub kind: CopyError,
    pub cause: String,
}

impl Failure {
    pub(super) fn new(kind: CopyError, cause: impl Into<String>) -> Self {
        Self {
            kind,
            cause: cause.into(),
        }
    }
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Self::new(CopyError::Failed, error.to_string())
    }
}

impl From<sqlx::Error> for Failure {
    fn from(error: sqlx::Error) -> Self {
        Self::new(CopyError::Failed, format!("the database: {error}"))
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        if NotReal::is(&error) || Inside::is(&error) {
            return Self::new(CopyError::Failed, error.to_string());
        }
        let kind = match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => CopyError::Full,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                CopyError::Refused
            }
            // The disk was pulled out.
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => CopyError::Unreachable,
            _ => CopyError::Failed,
        };
        // Its text names no file: only what was asked of the system has paths.
        Self::new(kind, format!("the disk of the copy: {}", error.kind()))
    }
}
