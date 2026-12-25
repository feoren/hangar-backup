//! Who a request is from. The two parts of the router let only those through who may use them, and
//! a handler says once more in its arguments whom it is for: one that takes an [`AdminSession`]
//! cannot run for a member, whichever part it lies in.

use std::sync::Arc;

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;

use super::cookies::{current_session, session_or_ticket};
use crate::admin::{AdminError, AdminSession, Session};
use crate::app::App;
use crate::http::error::{ApiError, ApiResult};

fn admin_only() -> ApiError {
    let message = "only the admin may do this";
    ApiError::new(StatusCode::FORBIDDEN, "admin_only", message)
}

/// For what members may use as well, each within what is given to them.
pub(super) async fn require_session(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let session = current_session(&app, request.headers()).await?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

/// [`require_session`] for what the browser loads by itself: a ticket does as well.
pub(super) async fn require_session_or_ticket(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let session =
        session_or_ticket(&app, request.method(), request.uri(), request.headers()).await?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

/// The same for the admin alone.
pub(super) async fn require_admin_or_ticket(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let session =
        session_or_ticket(&app, request.method(), request.uri(), request.headers()).await?;
    session.of_admin().ok_or_else(admin_only)?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

/// For everything else. A member hears so before anything of the request is looked at.
pub(super) async fn require_admin(
    State(app): State<Arc<App>>,
    mut request: Request,
    next: Next,
) -> ApiResult<Response> {
    let session = current_session(&app, request.headers()).await?;
    session.of_admin().ok_or_else(admin_only)?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

impl<S: Sync> FromRequestParts<S> for Session {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        let session = parts.extensions.get().copied();
        Ok(session.ok_or(AdminError::SignedOut)?)
    }
}

impl<S: Sync> FromRequestParts<S> for AdminSession {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let session = Session::from_request_parts(parts, state).await?;
        session.of_admin().ok_or_else(admin_only)
    }
}
