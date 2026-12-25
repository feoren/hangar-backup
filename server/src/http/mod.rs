//! The routes of `docs/http-api.md`. They only translate: rules live in [`crate::admin`],
//! [`crate::devices`], [`crate::jobs`] and [`crate::store`].

mod admin;
mod agent;
mod download;
mod error;
mod preview;
mod reading;
mod rescue;
mod setup;
mod share;
mod zip;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state, map_response, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use http_body_util::BodyExt as _;
use serde::de::DeserializeOwned;

pub use admin::Health;
use error::{ApiError, ApiResult};

use crate::app::App;
use crate::web;

const MAX_BODY_BYTES: usize = 256 * 1024;
/// Of a body that is refused before it is read.
const MAX_UNREAD_BYTES: usize = 1024 * 1024;
const UNREAD_TIME: Duration = Duration::from_secs(5);
/// Longer than a poll is held.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Longer than the server waits for a device to look through folders.
const ASKING_TIMEOUT: Duration = Duration::from_secs(crate::measure::MEASURE_WAIT.as_secs() + 30);

pub fn router(app: Arc<App>) -> Router {
    let api = Router::new()
        .nest("/api/v1", admin::router(&app))
        .nest("/api/v1/rescue", rescue::router(&app))
        .nest("/api/v1/share", share::router())
        .nest("/agent/v1", agent::router(&app))
        .layer(from_fn(|request, next| {
            deadline(REQUEST_TIMEOUT, request, next)
        }))
        .layer(from_fn(announced))
        .merge(
            Router::new()
                .nest("/api/v1", admin::asking(&app))
                .layer(from_fn(|request, next| {
                    deadline(ASKING_TIMEOUT, request, next)
                }))
                .layer(from_fn(announced)),
        )
        .merge(
            Router::new()
                .nest("/agent/v1", agent::uploads(&app))
                .nest("/api/v1/rescue", rescue::reading(&app))
                .layer(from_fn_with_state(app.clone(), upload_deadline)),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .route("/downloads/{file}", get(setup::program));
    let hsts = strict_transport(&app);
    api.fallback(web::serve)
        .layer(map_response(move |response| protect(response, hsts)))
        .with_state(app)
}

/// Whether browsers reach the server only by HTTPS: with its own certificate, or by the address of
/// a proxy that has one. A browser ignores the header on a connection whose certificate it does
/// not trust, so a certificate the server made itself does not lock anybody out.
fn strict_transport(app: &App) -> bool {
    app.tls
        || app
            .public_url
            .as_deref()
            .is_some_and(|url| url.starts_with("https://"))
}

/// A year; not for subdomains, which may be other servers.
const STRICT_TRANSPORT: &str = "max-age=31536000";

/// On every answer. Only the server's own files run in the page, and no other site may frame it.
/// What an answer sets itself stays.
const PROTECTION: [(HeaderName, &str); 7] = [
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
    ),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
    // No search engine and no collector of training data has any business here. Those that do not
    // keep to it still get no further than the sign-in.
    (
        HeaderName::from_static("x-robots-tag"),
        "noindex, nofollow, noarchive, nosnippet, noimageindex, noai, noimageai",
    ),
    (
        HeaderName::from_static("permissions-policy"),
        "camera=(), microphone=(), geolocation=(), payment=(), usb=(), browsing-topics=()",
    ),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    ),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    ),
];

async fn protect(mut response: Response, hsts: bool) -> Response {
    let headers = response.headers_mut();
    for (name, value) in PROTECTION {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    if hsts {
        headers
            .entry(header::STRICT_TRANSPORT_SECURITY)
            .or_insert(HeaderValue::from_static(STRICT_TRANSPORT));
    }
    response
}

/// A client that sends its body drop by drop does not keep a connection for long, and no answer
/// of the API is kept by a browser.
async fn deadline(limit: Duration, request: Request, next: Next) -> Response {
    let mut response = tokio::time::timeout(limit, next.run(request))
        .await
        .unwrap_or_else(|_| {
            ApiError::new(
                StatusCode::REQUEST_TIMEOUT,
                "timeout",
                "the request took too long",
            )
            .into_response()
        });
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Whoever says beforehand that the body is too large need not send it. Some of it is still taken and
/// thrown away beside the answer: a connection that ends while the other side writes takes the answer
/// along.
async fn announced(request: Request, next: Next) -> ApiResult<Response> {
    let length = request.headers().get(header::CONTENT_LENGTH);
    let length = length.and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
    if length.is_some_and(|length| length > MAX_BODY_BYTES as u64) {
        let mut body = request.into_body();
        let rest = async move {
            let mut left = MAX_UNREAD_BYTES;
            while let Some(Ok(piece)) = body.frame().await {
                left = match left.checked_sub(piece.data_ref().map_or(0, |data| data.len())) {
                    Some(left) => left,
                    None => break,
                };
            }
        };
        tokio::spawn(tokio::time::timeout(UNREAD_TIME, rest));
        return Err(ApiError::too_large());
    }
    Ok(next.run(request).await)
}

/// For chunks and pages: a slow line may take its time, as long as a body at the pace needs.
async fn upload_deadline(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let limit = agent::upload_time(&app, &request);
    deadline(limit, request, next).await
}

/// The address a request comes from, put there by the connection loop.
#[derive(Debug, Clone, Copy)]
pub struct Client(pub IpAddr);

impl<S: Sync> FromRequestParts<S> for Client {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        parts.extensions.get().copied().ok_or_else(|| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the request has no address",
            )
        })
    }
}

/// A JSON body, refused with the API's own errors.
struct Body<T>(T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        let Json(value) = Json::from_request(request, state).await?;
        Ok(Self(value))
    }
}
