//! Error answers: a stable code the web interface translates, and a short English text. Causes
//! inside the server go to its log only.

use axum::extract::rejection::{FormRejection, JsonRejection, PathRejection, QueryRejection};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hangar_backup_protocol::admin::ErrorBody;

use super::download::BUSY_SECONDS;
use crate::admin::AdminError;
use crate::app::UpdateError;
use crate::check::CheckError;
use crate::copy::CopyingError;
use crate::devices::DeviceError;
use crate::drill::DrillError;
use crate::exports::ExportError;
use crate::jobs::JobsError;
use crate::members::MemberError;
use crate::notices::NoticeError;
use crate::passkeys::PasskeyError;
use crate::rescue::RescueError;
use crate::restores::RestoreError;
use crate::second_factor::FactorError;
use crate::shares::ShareError;
use crate::store::{ObjectError, StoreError};
use crate::tickets::TicketError;

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after: Option<u64>,
    /// When what is locked can go, in seconds since 1970.
    until: Option<i64>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
            until: None,
        }
    }

    pub fn too_many_attempts(seconds: u64) -> Self {
        Self {
            retry_after: Some(seconds),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_attempts",
                "too many failed attempts; wait a while",
            )
        }
    }

    fn code_paused(seconds: u64, error: &dyn std::fmt::Display) -> Self {
        Self {
            retry_after: Some(seconds),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "code_paused",
                error.to_string(),
            )
        }
    }

    pub fn too_large() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "bad_request",
            "the request is too large",
        )
    }

    fn too_often(seconds: u64, error: &dyn std::fmt::Display) -> Self {
        Self {
            retry_after: Some(seconds),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_restores",
                error.to_string(),
            )
        }
    }

    /// Too many at once; the client may ask again after `seconds`.
    pub fn busy(seconds: u64) -> Self {
        Self {
            retry_after: Some(seconds),
            ..Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "too many downloads at once; try again shortly",
            )
        }
    }

    fn locked(until: i64, error: &dyn std::fmt::Display) -> Self {
        Self {
            until: Some(until),
            ..Self::new(StatusCode::CONFLICT, "locked", error.to_string())
        }
    }

    /// The work is not done yet; the same request goes on with it.
    pub fn unfinished() -> Self {
        Self {
            message: "not everything is read yet; ask again".to_owned(),
            ..Self::busy(1)
        }
    }

    fn internal(cause: &dyn std::fmt::Display) -> Self {
        eprintln!("error: {cause}");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the server has a problem; its log says more",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorBody {
            code: self.code.into(),
            message: self.message,
            until: self.until,
        };
        let mut response = (self.status, Json(body)).into_response();
        // The answer to HEAD has no body to read it from.
        let code = HeaderValue::from_static(self.code);
        response.headers_mut().insert("x-error-code", code);
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}

impl From<TicketError> for ApiError {
    fn from(error: TicketError) -> Self {
        match error {
            TicketError::Address => {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, "query", error.to_string())
            }
            TicketError::Random(cause) => Self::internal(&cause),
        }
    }
}

impl From<AdminError> for ApiError {
    fn from(error: AdminError) -> Self {
        let (status, code) = match &error {
            AdminError::WrongCode => (StatusCode::FORBIDDEN, "wrong_code"),
            AdminError::WrongPassword => (StatusCode::FORBIDDEN, "wrong_password"),
            AdminError::Invite => (StatusCode::FORBIDDEN, "invite"),
            AdminError::Passkey => (StatusCode::FORBIDDEN, "passkey"),
            AdminError::PasswordLength => (StatusCode::UNPROCESSABLE_ENTITY, "password_length"),
            AdminError::PasswordCommon => (StatusCode::UNPROCESSABLE_ENTITY, "password_common"),
            AdminError::AlreadySetUp => (StatusCode::CONFLICT, "already_set_up"),
            AdminError::NotSetUp => (StatusCode::CONFLICT, "not_set_up"),
            AdminError::SignedOut => (StatusCode::UNAUTHORIZED, "signed_out"),
            AdminError::Factor(error) => match error {
                FactorError::CodeNeeded => (StatusCode::UNAUTHORIZED, "code_needed"),
                FactorError::Code => (StatusCode::UNAUTHORIZED, "code"),
                FactorError::Paused(seconds) => return Self::code_paused(*seconds, error),
                FactorError::AlreadyOn => (StatusCode::CONFLICT, "already_on"),
                FactorError::NotBegun => (StatusCode::CONFLICT, "not_begun"),
                FactorError::SignedOut => (StatusCode::UNAUTHORIZED, "signed_out"),
                FactorError::Unreadable
                | FactorError::Random(_)
                | FactorError::Seal(_)
                | FactorError::Sticks(_)
                | FactorError::Database(_) => return Self::internal(error),
            },
            AdminError::Random(_)
            | AdminError::Hash(_)
            | AdminError::Database(_)
            | AdminError::Stopping => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<PasskeyError> for ApiError {
    fn from(error: PasskeyError) -> Self {
        let (status, code) = match error {
            PasskeyError::NoHost => (StatusCode::CONFLICT, "address"),
            PasskeyError::Name => (StatusCode::UNPROCESSABLE_ENTITY, "name"),
            PasskeyError::TooMany => (StatusCode::CONFLICT, "too_many_passkeys"),
            PasskeyError::NotBegun => (StatusCode::CONFLICT, "not_begun"),
            PasskeyError::Unknown => (StatusCode::NOT_FOUND, "not_found"),
            PasskeyError::Admin(error) => return error.into(),
            PasskeyError::Random(_) | PasskeyError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<MemberError> for ApiError {
    fn from(error: MemberError) -> Self {
        let (status, code) = match &error {
            MemberError::Name | MemberError::Device => (StatusCode::UNPROCESSABLE_ENTITY, "member"),
            MemberError::NameTaken => (StatusCode::CONFLICT, "name"),
            MemberError::TooMany => (StatusCode::CONFLICT, "too_many"),
            MemberError::Unconfirmed => (StatusCode::FORBIDDEN, "wrong_password"),
            MemberError::Unknown => (StatusCode::NOT_FOUND, "not_found"),
            MemberError::Random(_) | MemberError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

/// Of the list of what happened, which has no errors of its own.
impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        Self::internal(&error)
    }
}

impl From<NoticeError> for ApiError {
    fn from(error: NoticeError) -> Self {
        match &error {
            NoticeError::Settings(_) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "notices",
                error.to_string(),
            ),
            NoticeError::Unconfirmed => {
                Self::new(StatusCode::FORBIDDEN, "wrong_password", error.to_string())
            }
            NoticeError::FormerChannels => Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "notices_waiting",
                error.to_string(),
            ),
            NoticeError::Unreadable | NoticeError::Seal(_) | NoticeError::Database(_) => {
                Self::internal(&error)
            }
        }
    }
}

impl From<CheckError> for ApiError {
    fn from(error: CheckError) -> Self {
        let (status, code) = match error {
            CheckError::Days => (StatusCode::UNPROCESSABLE_ENTITY, "check"),
            CheckError::Running => (StatusCode::CONFLICT, "running"),
            CheckError::Store(error) => return error.into(),
            CheckError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<CopyingError> for ApiError {
    fn from(error: CopyingError) -> Self {
        let (status, code) = match error {
            CopyingError::Target(_) => (StatusCode::UNPROCESSABLE_ENTITY, "copy_target"),
            CopyingError::Unconfirmed => (StatusCode::FORBIDDEN, "wrong_password"),
            CopyingError::Running => (StatusCode::CONFLICT, "running"),
            CopyingError::Foreign => (StatusCode::CONFLICT, "foreign"),
            // The web interface shows the kind; the cause stays here.
            CopyingError::Place(failure) => {
                eprintln!("error: the second copy: {}", failure.cause);
                let message = "the place of the second copy does not take it; the log says why";
                return Self::new(StatusCode::BAD_GATEWAY, "copy_place", message);
            }
            CopyingError::Store(error) => return error.into(),
            CopyingError::Unreadable | CopyingError::Seal(_) | CopyingError::Database(_) => {
                return Self::internal(&error)
            }
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<DeviceError> for ApiError {
    fn from(error: DeviceError) -> Self {
        let (status, code) = match &error {
            DeviceError::Invite => (StatusCode::FORBIDDEN, "invite"),
            DeviceError::Name => (StatusCode::UNPROCESSABLE_ENTITY, "name"),
            DeviceError::Version => (StatusCode::UNPROCESSABLE_ENTITY, "version"),
            DeviceError::Unknown => (StatusCode::NOT_FOUND, "not_found"),
            DeviceError::Limits => (StatusCode::UNPROCESSABLE_ENTITY, "limits"),
            DeviceError::Pause => (StatusCode::UNPROCESSABLE_ENTITY, "pause"),
            DeviceError::Quota => (StatusCode::UNPROCESSABLE_ENTITY, "quota"),
            DeviceError::Look => (StatusCode::UNPROCESSABLE_ENTITY, "look"),
            DeviceError::Unsupported => (StatusCode::CONFLICT, "unsupported"),
            DeviceError::Restoring => (StatusCode::CONFLICT, "restoring"),
            DeviceError::Locked { until } => return Self::locked(*until, &error),
            DeviceError::Token => (StatusCode::UNAUTHORIZED, "token"),
            DeviceError::Random(_) | DeviceError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<UpdateError> for ApiError {
    fn from(error: UpdateError) -> Self {
        match error {
            UpdateError::Device(error) => error.into(),
            UpdateError::Jobs(error) => error.into(),
            UpdateError::Agents(error) => error.into(),
        }
    }
}

impl From<JobsError> for ApiError {
    fn from(error: JobsError) -> Self {
        let (status, code) = match &error {
            JobsError::Settings(_) => (StatusCode::UNPROCESSABLE_ENTITY, "job"),
            JobsError::Unknown => (StatusCode::NOT_FOUND, "not_found"),
            JobsError::Unconfirmed => (StatusCode::FORBIDDEN, "wrong_password"),
            JobsError::Method => (StatusCode::CONFLICT, "method"),
            JobsError::Content => (StatusCode::CONFLICT, "content"),
            JobsError::IsImage => (StatusCode::CONFLICT, "image"),
            JobsError::NotImage => (StatusCode::CONFLICT, "not_image"),
            JobsError::InUse => (StatusCode::CONFLICT, "in_use"),
            JobsError::Running => (StatusCode::CONFLICT, "already_running"),
            JobsError::Paused => (StatusCode::CONFLICT, "paused"),
            JobsError::Quota => (StatusCode::CONFLICT, "quota"),
            JobsError::NoUpdate => (StatusCode::CONFLICT, "no_update"),
            JobsError::NoBackup => (StatusCode::CONFLICT, "no_backup"),
            JobsError::TrialDays => (StatusCode::UNPROCESSABLE_ENTITY, "trials"),
            JobsError::Move => (StatusCode::UNPROCESSABLE_ENTITY, "move"),
            JobsError::Never => (StatusCode::NOT_FOUND, "never"),
            JobsError::Hidden => (StatusCode::UNPROCESSABLE_ENTITY, "path"),
            JobsError::RequestUsed => (StatusCode::CONFLICT, "request_used"),
            JobsError::Paths | JobsError::Folder => (StatusCode::UNPROCESSABLE_ENTITY, "paths"),
            JobsError::Target => (StatusCode::UNPROCESSABLE_ENTITY, "target"),
            JobsError::Platform => (StatusCode::CONFLICT, "platform"),
            JobsError::Unsupported => (StatusCode::CONFLICT, "unsupported"),
            JobsError::Copy => (StatusCode::UNPROCESSABLE_ENTITY, "copy"),
            JobsError::TooMany => (StatusCode::CONFLICT, "too_many_restores"),
            JobsError::TooOften { seconds } => return Self::too_often(*seconds, &error),
            JobsError::Handed => (StatusCode::CONFLICT, "handed_out"),
            JobsError::Over => (StatusCode::CONFLICT, "over"),
            JobsError::Restoring => (StatusCode::CONFLICT, "restoring"),
            JobsError::Locked { until } => return Self::locked(*until, &error),
            JobsError::Detached => (StatusCode::CONFLICT, "detached"),
            JobsError::RestoringFiles => (StatusCode::CONFLICT, "restoring_files"),
            JobsError::Answer => (StatusCode::UNPROCESSABLE_ENTITY, "answer"),
            JobsError::Stopping
            | JobsError::Database(_)
            | JobsError::Damaged(_)
            | JobsError::Seal(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<RestoreError> for ApiError {
    fn from(error: RestoreError) -> Self {
        match error {
            RestoreError::Order(error) => error.into(),
            RestoreError::Store(error) => error.into(),
            RestoreError::NotIncluded => {
                Self::new(StatusCode::FORBIDDEN, "not_included", error.to_string())
            }
            RestoreError::NoPage => {
                Self::new(StatusCode::NOT_FOUND, "not_found", error.to_string())
            }
        }
    }
}

impl From<ShareError> for ApiError {
    fn from(error: ShareError) -> Self {
        let (status, code) = match error {
            ShareError::Gone => (StatusCode::NOT_FOUND, "share_gone"),
            ShareError::Unknown => (StatusCode::NOT_FOUND, "not_found"),
            ShareError::Limits | ShareError::NotAFile => (StatusCode::BAD_REQUEST, "bad_request"),
            ShareError::TooLarge => (StatusCode::UNPROCESSABLE_ENTITY, "share_large"),
            ShareError::PasswordLength => (StatusCode::UNPROCESSABLE_ENTITY, "password_length"),
            ShareError::Password => (StatusCode::FORBIDDEN, "share_password"),
            ShareError::Busy => return Self::busy(BUSY_SECONDS),
            ShareError::Stopping => return Self::internal(&error),
            ShareError::TooMany => (StatusCode::CONFLICT, "too_many_shares"),
            ShareError::Store(error) => return error.into(),
            ShareError::Unreadable(_)
            | ShareError::Random(_)
            | ShareError::Hash(_)
            | ShareError::Seal(_)
            | ShareError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<ExportError> for ApiError {
    fn from(error: ExportError) -> Self {
        match error {
            ExportError::Password(error) => error.into(),
            ExportError::Busy => Self::busy(BUSY_SECONDS),
            ExportError::Seal(_)
            | ExportError::Random(_)
            | ExportError::Database(_)
            | ExportError::Stopping => Self::internal(&error),
        }
    }
}

impl From<RescueError> for ApiError {
    fn from(error: RescueError) -> Self {
        let (status, code) = match error {
            RescueError::Code => (StatusCode::FORBIDDEN, "rescue_code"),
            RescueError::Unconfirmed => (StatusCode::FORBIDDEN, "wrong_password"),
            RescueError::Token => (StatusCode::UNAUTHORIZED, "token"),
            RescueError::Unknown => (StatusCode::NOT_FOUND, "not_found"),
            RescueError::NoImages => (StatusCode::CONFLICT, "no_backup"),
            RescueError::Disk => (StatusCode::UNPROCESSABLE_ENTITY, "target"),
            RescueError::Jobs(error) => return error.into(),
            RescueError::Random(_) | RescueError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

impl From<DrillError> for ApiError {
    fn from(error: DrillError) -> Self {
        let (status, code) = match error {
            DrillError::Days | DrillError::KeyOnly => {
                (StatusCode::UNPROCESSABLE_ENTITY, "bad_request")
            }
            DrillError::NotDone => (StatusCode::CONFLICT, "drill"),
            DrillError::WrongKey => (StatusCode::FORBIDDEN, "wrong_key"),
            DrillError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

/// Part of a backup is gone for good: asking again does not help, the log has to say so.
fn damaged(error: &StoreError) -> ApiError {
    eprintln!("error: {error}");
    let message = "this part of the backup is damaged or missing";
    ApiError::new(StatusCode::GONE, "damaged", message)
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        if error.is_disk_full() {
            // The log learns why; the client only that it has to wait for room. Neither hears a
            // path, a name or a key.
            eprintln!("error: {}", disk_full_cause(&error));
            return Self::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "disk_full",
                "the server's disk is full; nothing more can be stored until there is room",
            );
        }
        let (status, code) = match &error {
            error if error.is_damage() => return damaged(error),
            StoreError::NotListed | StoreError::Withdrawn => (StatusCode::NOT_FOUND, "not_found"),
            StoreError::NothingToTry => (StatusCode::CONFLICT, "no_backup"),
            StoreError::NotComparable => (StatusCode::UNPROCESSABLE_ENTITY, "snapshots"),
            StoreError::NoFiles => (StatusCode::CONFLICT, "content"),
            StoreError::Cursor => (StatusCode::UNPROCESSABLE_ENTITY, "query"),
            StoreError::Restoring(_) => (StatusCode::CONFLICT, "restoring"),
            StoreError::Kept(_) => (StatusCode::CONFLICT, "kept"),
            StoreError::Locked { until, .. } => return Self::locked(*until, &error),
            StoreError::LockDays => (StatusCode::UNPROCESSABLE_ENTITY, "lock"),
            StoreError::LockUnconfirmed => (StatusCode::FORBIDDEN, "wrong_password"),
            StoreError::NoDevice(_) | StoreError::NoConcern(_) => {
                (StatusCode::NOT_FOUND, "not_found")
            }
            StoreError::KeepLabel => (StatusCode::UNPROCESSABLE_ENTITY, "label"),
            StoreError::TooManyIds => (StatusCode::UNPROCESSABLE_ENTITY, "too_many"),
            StoreError::Order => (StatusCode::UNPROCESSABLE_ENTITY, "order"),
            StoreError::Image(_) => (StatusCode::UNPROCESSABLE_ENTITY, "image"),
            StoreError::WrongList => (StatusCode::CONFLICT, "wrong_list"),
            StoreError::ImageSnapshot(_) => (StatusCode::CONFLICT, "image"),
            StoreError::NoJob(_) => (StatusCode::NOT_FOUND, "not_found"),
            StoreError::NotRunning(_) => (StatusCode::CONFLICT, "not_running"),
            StoreError::Cancelled => (StatusCode::CONFLICT, "cancelled"),
            StoreError::Quota => (StatusCode::CONFLICT, "quota"),
            StoreError::TooManyRuns => {
                return Self {
                    retry_after: Some(10 * 60),
                    ..Self::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too_many_runs",
                        error.to_string(),
                    )
                }
            }
            StoreError::Paused => (StatusCode::CONFLICT, "paused"),
            StoreError::RestoringFiles => (StatusCode::CONFLICT, "restoring_files"),
            StoreError::PageConflict { .. } => (StatusCode::CONFLICT, "page_conflict"),
            StoreError::NoSnapshot(_) => (StatusCode::NOT_FOUND, "not_found"),
            StoreError::ChunksMissing => (StatusCode::UNPROCESSABLE_ENTITY, "chunks_missing"),
            StoreError::PagesMissing(_) => (StatusCode::UNPROCESSABLE_ENTITY, "pages_missing"),
            StoreError::PageLimits => (StatusCode::UNPROCESSABLE_ENTITY, "page_limits"),
            StoreError::Crumbs => (StatusCode::UNPROCESSABLE_ENTITY, "chunk"),
            StoreError::EmptyChunk | StoreError::Object(ObjectError::Mismatch) => {
                (StatusCode::UNPROCESSABLE_ENTITY, "chunk")
            }
            StoreError::Entry(_) => (StatusCode::UNPROCESSABLE_ENTITY, "entry"),
            StoreError::NotAnEnd => (StatusCode::UNPROCESSABLE_ENTITY, "state"),
            StoreError::Object(ObjectError::TooLarge { .. }) => {
                (StatusCode::PAYLOAD_TOO_LARGE, "too_large")
            }
            StoreError::Object(_)
            | StoreError::Key(_)
            | StoreError::Folder { .. }
            | StoreError::InUse(_)
            | StoreError::DatabaseLost(_)
            | StoreError::DatabaseThere(_)
            | StoreError::NotWritten
            | StoreError::NoManifests(_)
            | StoreError::ManifestDamaged(_)
            | StoreError::Conflict(_)
            | StoreError::Swapped(_)
            | StoreError::Incomplete(_)
            | StoreError::NotDiscarded(_)
            | StoreError::Database(_)
            | StoreError::Migration(_)
            | StoreError::FileList { .. }
            | StoreError::Export(_)
            | StoreError::Stopping => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

/// Why the store is full, without the folder or object a [`StoreError`] may name.
fn disk_full_cause(error: &StoreError) -> String {
    match error {
        StoreError::Object(ObjectError::Full(reserve)) => {
            format!("the disk is full: backups leave {reserve} bytes free")
        }
        StoreError::Database(_) => "the database cannot grow: the disk is full".to_owned(),
        _ => "the disk is full".to_owned(),
    }
}

/// Does not repeat the parser's text: it can quote the body, which holds passwords and codes.
pub fn bad_request(status: StatusCode) -> ApiError {
    ApiError::new(
        status,
        "bad_request",
        "the request does not have the right form",
    )
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        bad_request(rejection.status())
    }
}

impl From<PathRejection> for ApiError {
    fn from(rejection: PathRejection) -> Self {
        bad_request(rejection.status())
    }
}

impl From<FormRejection> for ApiError {
    fn from(rejection: FormRejection) -> Self {
        bad_request(rejection.status())
    }
}

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        bad_request(rejection.status())
    }
}
