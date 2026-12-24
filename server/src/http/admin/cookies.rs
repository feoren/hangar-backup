//! The cookies of the web interface: the session's and the known browser's.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::admin::{AdminError, Session, SESSION_LIFE_MS};
use crate::app::App;
use crate::browsers;
use crate::clock::now_ms;
use crate::http::error::ApiResult;
use crate::person::Person;

/// The session's cookie over plain HTTP, which only a server on loopback may speak to browsers.
pub(super) const COOKIE: &str = "hangar_backup_session";
/// Over HTTPS the browser keeps a cookie of this name only from an encrypted page, with `Secure`,
/// `Path=/` and no `Domain` (RFC 6265bis, cookie prefixes): neither a plain HTTP page nor another
/// host under the same domain can set or replace it. Cookies do not tell ports apart, so any
/// other HTTPS service on the same host name still receives it and can set or replace it;
/// `docs/self-hosting.md` therefore asks for a host name of its own.
const HOST_COOKIE: &str = "__Host-hangar_backup_session";
/// The known browser's cookie over HTTPS: kept only with `Secure`, so no plain HTTP page on the
/// host can plant cookies of this name that come first and hide the real one.
const SECURE_BROWSER_COOKIE: &str = "__Secure-hangar_backup_browser";
/// Cookies of one name that are looked at; more are ignored, so nobody makes the server check a
/// long list.
const MAX_COOKIES: usize = 4;

pub(super) fn cookie_values<'a>(
    headers: &'a HeaderMap,
    name: &'a str,
) -> impl Iterator<Item = &'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(move |(key, value)| (key == name).then_some(value))
        .take(MAX_COOKIES)
}

/// The name the session's cookie has on this server. Only this one is read: over HTTPS a cookie
/// without the prefix may come from a page that was not encrypted.
fn session_cookie(app: &App) -> &'static str {
    if app.is_https() {
        HOST_COOKIE
    } else {
        COOKIE
    }
}

pub(super) fn browser_cookie(app: &App) -> &'static str {
    if app.is_https() {
        SECURE_BROWSER_COOKIE
    } else {
        browsers::COOKIE
    }
}

pub(super) async fn current_session(app: &App, headers: &HeaderMap) -> Result<Session, AdminError> {
    // Without the prefix, over HTTP on loopback, one of the same name set for a longer path comes
    // first; it must not hide the real one.
    for token in cookie_values(headers, session_cookie(app)) {
        match app.admin.session(token, now_ms()).await {
            Err(AdminError::SignedOut) => {}
            found => return found,
        }
    }
    Err(AdminError::SignedOut)
}

pub(super) fn cookie(app: &App, token: &str, seconds: i64) -> ApiResult<HeaderValue> {
    set_cookie(app, session_cookie(app), token, "/", seconds)
}

fn set_cookie(
    app: &App,
    name: &str,
    value: &str,
    path: &str,
    seconds: i64,
) -> ApiResult<HeaderValue> {
    let secure = if app.is_https() { "; Secure" } else { "" };
    let text = format!(
        "{name}={value}; Path={path}; Max-Age={seconds}; HttpOnly; SameSite=Strict{secure}"
    );
    let mut value = HeaderValue::from_str(&text).map_err(|_| AdminError::SignedOut)?;
    value.set_sensitive(true);
    Ok(value)
}

/// The browser's own cookie for the limit on guessing, new after each right password. Only the
/// routes below `/api/v1` see it.
pub(super) async fn known_browser(app: &App, who: Person) -> ApiResult<Option<HeaderValue>> {
    match app.admin.browser_cookie(who).await? {
        Some(value) => Ok(Some(set_cookie(
            app,
            browser_cookie(app),
            &value,
            "/api/v1",
            browsers::LIFE_SECONDS,
        )?)),
        None => Ok(None),
    }
}

/// No content, with the session's cookie when there is one, and the browser's for this person.
pub(super) async fn with_cookies(
    app: &App,
    session: Option<&str>,
    who: Person,
) -> ApiResult<Response> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    if let Some(token) = session {
        headers.append(
            header::SET_COOKIE,
            cookie(app, token, SESSION_LIFE_MS / 1000)?,
        );
    }
    if let Some(browser) = known_browser(app, who).await? {
        headers.append(header::SET_COOKIE, browser);
    }
    // Versions before the prefixes set these over HTTPS as well. Their sessions ended with the
    // update (migration 0009); the browser need not go on sending them to every port of the host.
    if app.is_https() {
        headers.append(header::SET_COOKIE, set_cookie(app, COOKIE, "", "/", 0)?);
        let old_browser = set_cookie(app, browsers::COOKIE, "", "/api/v1", 0)?;
        headers.append(header::SET_COOKIE, old_browser);
    }
    Ok(response)
}
