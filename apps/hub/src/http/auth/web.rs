//! Web UI authentication: the native same-origin login form and logout.
//!
//! The form submits the one shared Web login credential — a randomly generated Web Admin
//! Token or an operator-chosen passphrase. A successful login issues a separate opaque
//! random browser session; only that session value is ever placed in the `HttpOnly` cookie.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header::CONTENT_TYPE, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use myrlet_protocol::{WEB_ADMIN_COOKIE, WEB_ADMIN_COOKIE_MAX_AGE_SECONDS};

use crate::auth::web_cookie_token;
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

use super::origin::{ensure_same_origin, request_is_https};

/// Largest accepted Web login form body: one field with one credential.
const MAX_LOGIN_BODY_BYTES: usize = 8 * 1024;

/// `POST /v1/auth/web/login`: native same-origin form post that sets the HttpOnly cookie.
///
/// This is the sole bounded-body exception to authentication-before-body-parsing: the
/// submitted credential *is* the login secret. The body is never logged, and the cookie
/// carries a freshly issued opaque session, never the submitted credential.
pub async fn web_login(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    if !state.config.ui_enabled {
        return Err(ApiError::not_found());
    }
    let secure = request_is_https(&headers);
    // The form cannot be a JSON command, so the origin and content-type checks stay here,
    // outside the body read. The body itself is read inside `run_bounded`, so the same
    // timeout and concurrency permit bound a slow or oversized login.
    ensure_same_origin(&headers)?;
    require_form_content_type(&headers)?;
    // Admit a login to the bounded KDF pool before entering the global command pool, and
    // never wait for a slot: a burst of unauthenticated logins must not hold global command
    // permits while queued behind the four concurrent derivations.
    let permit = state
        .web_login_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    let bounded = state.clone();
    let session = crate::http::run_bounded(state, async move {
        let bytes = read_bounded(body, MAX_LOGIN_BODY_BYTES).await?;
        let form = std::str::from_utf8(&bytes)
            .map_err(|_| ApiError::bad_request("the login form is not valid UTF-8"))?;
        let submitted = form_field(form, "password").ok_or_else(|| {
            ApiError::bad_request("the login form must carry one `password` field")
        })?;
        let Some(verifier) = bounded
            .store
            .web_credential_verifier()
            .await
            .map_err(ApiError::from)?
        else {
            return Err(ApiError::unauthorized());
        };
        // A passphrase verifier is deliberately costed. The admission permit acquired by
        // the handler bounds CPU use, and the derivation stays off the async worker threads.
        let expected = verifier.clone();
        let valid = tokio::task::spawn_blocking(move || {
            myrlet_protocol::verify_web_credential(&expected, &submitted)
        })
        .await
        .map_err(|_| ApiError::internal())?;
        drop(permit);
        if !valid {
            return Err(ApiError::unauthorized());
        }
        // The session is issued only if the stored credential is still the one just
        // verified, so a concurrent rotation cannot leave a live session behind.
        bounded
            .store
            .create_web_admin_session(verifier, now_ms())
            .await
            .map_err(ApiError::from)?
            .ok_or_else(ApiError::unauthorized)
    })
    .await?;
    let mut response = StatusCode::SEE_OTHER.into_response();
    response
        .headers_mut()
        .insert(axum::http::header::LOCATION, HeaderValue::from_static("/"));
    if let Ok(cookie) = HeaderValue::from_str(&web_cookie(&session, secure, false)) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// `POST /v1/auth/web/logout`: clear this browser's cookie and end that session.
pub async fn web_logout(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // Logout is a same-origin cookie operation; a missing Origin is refused like a
    // mismatched one, so a bare cross-site form cannot silently clear a session either.
    ensure_same_origin(&headers)?;
    let secure = request_is_https(&headers);
    if let Some(session) = web_cookie_token(&headers) {
        // A failed server-side delete must not look like a successful logout: the cookie
        // would be cleared in the browser while a copied session row stayed valid.
        state
            .store
            .delete_web_admin_session(session.to_string())
            .await
            .map_err(ApiError::from)?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(cookie) = HeaderValue::from_str(&web_cookie("", secure, true)) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}
/// Build the `myrlet_admin` cookie; `clear` sends `Max-Age=0`.
fn web_cookie(token: &str, secure: bool, clear: bool) -> String {
    let mut cookie = format!("{WEB_ADMIN_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict");
    if clear {
        cookie.push_str("; Max-Age=0");
    } else {
        cookie.push_str(&format!("; Max-Age={WEB_ADMIN_COOKIE_MAX_AGE_SECONDS}"));
    }
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

/// Read exactly one form field, URL-decoding its value; unknown fields are ignored.
fn form_field(form: &str, name: &str) -> Option<String> {
    let mut found = None;
    for pair in form.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if decode(key) == name {
            found = Some(decode(value));
        }
    }
    found
}

/// Percent-decode one `application/x-www-form-urlencoded` component (`+` means space).
fn decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Buffer one bounded body without decoding JSON.
async fn read_bounded(body: Body, max_bytes: usize) -> Result<Vec<u8>, ApiError> {
    let mut stream = body.into_data_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|_| ApiError::bad_request("the request body could not be read"))?;
        if buffer.len() + chunk.len() > max_bytes {
            return Err(ApiError::payload_too_large());
        }
        buffer.extend_from_slice(&chunk);
    }
    Ok(buffer)
}

/// A login form must declare the form content type.
pub(crate) fn require_form_content_type(headers: &HeaderMap) -> Result<(), ApiError> {
    let value = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if value.split(';').next().is_some_and(|kind| {
        kind.trim()
            .eq_ignore_ascii_case("application/x-www-form-urlencoded")
    }) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "the login form must be application/x-www-form-urlencoded",
        ))
    }
}
