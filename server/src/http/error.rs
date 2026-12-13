//! Error answers: a stable code the web interface translates, and a short English text. Causes
//! inside the server go to its log only.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hangar_backup_protocol::admin::ErrorBody;

use crate::admin::AdminError;
use crate::devices::DeviceError;

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    retry_after: Option<u64>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after: None,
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
        };
        let mut response = (self.status, Json(body)).into_response();
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}

impl From<AdminError> for ApiError {
    fn from(error: AdminError) -> Self {
        let (status, code) = match &error {
            AdminError::WrongCode => (StatusCode::FORBIDDEN, "wrong_code"),
            AdminError::WrongPassword => (StatusCode::FORBIDDEN, "wrong_password"),
            AdminError::PasswordLength => (StatusCode::UNPROCESSABLE_ENTITY, "password_length"),
            AdminError::AlreadySetUp => (StatusCode::CONFLICT, "already_set_up"),
            AdminError::NotSetUp => (StatusCode::CONFLICT, "not_set_up"),
            AdminError::SignedOut => (StatusCode::UNAUTHORIZED, "signed_out"),
            AdminError::Random(_)
            | AdminError::Hash(_)
            | AdminError::Database(_)
            | AdminError::Stopping => return Self::internal(&error),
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
            DeviceError::Token => (StatusCode::UNAUTHORIZED, "token"),
            DeviceError::Random(_) | DeviceError::Database(_) => return Self::internal(&error),
        };
        Self::new(status, code, error.to_string())
    }
}

/// Does not repeat the parser's text: it can quote the body, which holds passwords and codes.
fn bad_request(status: StatusCode) -> ApiError {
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

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        bad_request(rejection.status())
    }
}
