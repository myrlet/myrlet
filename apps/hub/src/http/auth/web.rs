//! Web UI authentication: the native same-origin login form and logout.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header::CONTENT_TYPE, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use myrlet_protocol::{WEB_ADMIN_COOKIE, WEB_ADMIN_COOKIE_MAX_AGE_SECONDS};

use crate::error::ApiError;
use crate::state::HubState;

use super::origin::{ensure_same_origin, request_is_https};

/// Largest accepted Web login form body: one field with one token.
const MAX_LOGIN_BODY_BYTES: usize = 8 * 1024;

/// `POST /v1/auth/web/login`: native same-origin form post that sets the HttpOnly cookie.
///
/// This is the sole bounded-body exception to authentication-before-body-parsing: the
/// submitted token *is* the credential. The body is never logged.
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
    let bounded = state.clone();
    let token = crate::http::run_bounded(state, async move {
        let bytes = read_bounded(body, MAX_LOGIN_BODY_BYTES).await?;
        let form = std::str::from_utf8(&bytes)
            .map_err(|_| ApiError::bad_request("the login form is not valid UTF-8"))?;
        let token = form_field(form, "token")
            .ok_or_else(|| ApiError::bad_request("the login form must carry one `token` field"))?;
        if bounded
            .store
            .authenticate_web_token(token.clone())
            .await
            .map_err(ApiError::from)?
            .is_none()
        {
            return Err(ApiError::unauthorized());
        }
        Ok(token)
    })
    .await?;
    let mut response = StatusCode::SEE_OTHER.into_response();
    response
        .headers_mut()
        .insert(axum::http::header::LOCATION, HeaderValue::from_static("/"));
    if let Ok(cookie) = HeaderValue::from_str(&web_cookie(&token, secure, false)) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// `POST /v1/auth/web/logout`: clear this browser's cookie only.
pub async fn web_logout(
    State(_state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // Logout is a same-origin cookie operation; a missing Origin is refused like a
    // mismatched one, so a bare cross-site form cannot silently clear a session either.
    ensure_same_origin(&headers)?;
    let secure = request_is_https(&headers);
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
