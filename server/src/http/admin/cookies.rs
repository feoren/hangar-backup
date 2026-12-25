//! What a browser shows of a session: its cookie together with the secret of the page, or with a
//! ticket for what it loads by itself. And the cookie of a known browser.

use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use hangar_backup_protocol::admin as wire;

use crate::admin::{AdminError, Session, SignedIn, SESSION_LIFE_MS};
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
/// other HTTPS service on the same host name still receives it and can set or replace it. That is
/// why the cookie alone opens nothing: see [`SECRET_HEADER`].
const HOST_COOKIE: &str = "__Host-hangar_backup_session";
/// The secret the answer to signing in gave to the page. The page keeps it in `sessionStorage`,
/// which belongs to one origin with its port and to one tab, and no other service on the host ever
/// gets it.
const SECRET_HEADER: &str = "x-hangar-backup-session";
/// Before a ticket at the end of an address, see [`crate::tickets`].
const TICKET: &str = "ticket=";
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

/// Without the prefix, over HTTP on loopback, one of the same name set for a longer path comes
/// first; it must not hide the real one, so every one counts.
pub(super) fn session_tokens<'a>(app: &App, headers: &'a HeaderMap) -> Vec<&'a str> {
    cookie_values(headers, session_cookie(app)).collect()
}

pub(super) fn page_secret(headers: &HeaderMap) -> Result<&str, AdminError> {
    let secret = headers
        .get(SECRET_HEADER)
        .and_then(|value| value.to_str().ok());
    secret.ok_or(AdminError::SignedOut)
}

pub(super) async fn current_session(app: &App, headers: &HeaderMap) -> Result<Session, AdminError> {
    let secret = page_secret(headers)?;
    let tokens = session_tokens(app, headers);
    app.admin.session_of_page(&tokens, secret, now_ms()).await
}

/// [`current_session`], or for a GET a ticket at the end of its address.
pub(super) async fn session_or_ticket(
    app: &App,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Session, AdminError> {
    let address = uri.path_and_query().map_or("", |all| all.as_str());
    let ticketed = address
        .rsplit_once(TICKET)
        .and_then(|(before, ticket)| Some((before.strip_suffix(['?', '&'])?, ticket)));
    let Some((address, ticket)) =
        ticketed.filter(|_| method == Method::GET && !headers.contains_key(SECRET_HEADER))
    else {
        return current_session(app, headers).await;
    };
    let now_ms = now_ms();
    let session = app.tickets.redeem(ticket, address, now_ms);
    let session = session.ok_or(AdminError::SignedOut)?;
    let tokens = session_tokens(app, headers);
    app.admin.ticketed(session, &tokens, now_ms).await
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

/// The answer to signing in: the secret for the page, the cookies for the browser.
pub(super) async fn signed_in(app: &App, session: &SignedIn, who: Person) -> ApiResult<Response> {
    let secret = session.secret.to_string();
    let mut response = Json(wire::SignedIn { secret }).into_response();
    let cookie = cookie(app, &session.token, SESSION_LIFE_MS / 1000)?;
    response.headers_mut().append(header::SET_COOKIE, cookie);
    with_browser(app, response, who).await
}

/// No content, for somebody who is signed in and stays so with the same session.
pub(super) async fn still_signed_in(app: &App, who: Person) -> ApiResult<Response> {
    with_browser(app, StatusCode::NO_CONTENT.into_response(), who).await
}

/// With the cookie of the browser for this person.
async fn with_browser(app: &App, mut response: Response, who: Person) -> ApiResult<Response> {
    let headers = response.headers_mut();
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
