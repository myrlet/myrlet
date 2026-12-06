//! Admin authentication wire surface: Device Authorization, Web login/logout, and Admin
//! credential management routes (`hub-api.md#authentication-and-admin-credential-lifecycle`).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header::CONTENT_TYPE, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::StreamExt;
use myrlet_protocol::{
    AdminCredentialListResponse, AdminDeviceRequestListResponse, DeviceTokenResponse,
    RotateWebAdminTokenResponse, WEB_ADMIN_COOKIE, WEB_ADMIN_COOKIE_MAX_AGE_SECONDS,
};

use crate::auth::{self, AdminCredential};
use crate::error::ApiError;
use crate::http::run_bounded;
use crate::state::{now_ms, HubState};

/// Largest accepted Web login form body: one field with one token.
const MAX_LOGIN_BODY_BYTES: usize = 8 * 1024;

/// `POST /v1/auth/device-requests`: start one pending Device Authorization request.
pub async fn create_device_request(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let verification_url = format!("{}/", request_origin(&state, &headers));
    run_bounded(state.clone(), async move {
        let response = state
            .store
            .create_device_request(verification_url, now_ms())
            .await?;
        Ok((StatusCode::CREATED, Json(response)).into_response())
    })
    .await
}

/// `POST /v1/auth/device-token`: poll for approval and redeem exactly once.
pub async fn device_token(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let device_code = auth::extract_device(&headers)?.to_owned();
    run_bounded(state.clone(), async move {
        match state
            .store
            .redeem_device_code(state.hub_id.clone(), device_code, now_ms())
            .await?
        {
            DeviceTokenResponse::Pending {
                poll_interval_seconds,
            } => Ok((
                StatusCode::ACCEPTED,
                Json(DeviceTokenResponse::Pending {
                    poll_interval_seconds,
                }),
            )
                .into_response()),
            approved => Ok(Json(approved).into_response()),
        }
    })
    .await
}

/// `POST /v1/auth/web/login`: native same-origin form post that sets the HttpOnly cookie.
///
/// This is the sole bounded-body exception to authentication-before-body-parsing: the
/// submitted token *is* the credential. The body is never logged.
pub async fn web_login(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let secure = request_is_https(&headers);
    ensure_same_origin(&headers)?;
    require_form_content_type(&headers)?;
    let bytes = read_bounded(body, MAX_LOGIN_BODY_BYTES).await?;
    let form = std::str::from_utf8(&bytes)
        .map_err(|_| ApiError::bad_request("the login form is not valid UTF-8"))?;
    let token = form_field(form, "token")
        .ok_or_else(|| ApiError::bad_request("the login form must carry one `token` field"))?;
    let authenticated = state
        .store
        .authenticate_web_token(token.to_string())
        .await
        .map_err(ApiError::from)?
        .is_some();
    if !authenticated {
        return Err(ApiError::unauthorized());
    }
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
    ensure_same_origin_or_absent(&headers)?;
    let secure = request_is_https(&headers);
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(cookie) = HeaderValue::from_str(&web_cookie("", secure, true)) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// `GET /v1/admin/device-requests`: pending requests, never device codes.
pub async fn list_device_requests(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    let requests = state.store.list_pending_device_requests(now_ms()).await?;
    Ok(Json(AdminDeviceRequestListResponse { requests }).into_response())
}

/// `POST /v1/admin/device-requests/{requestId}/approve`.
pub async fn approve_device_request(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        state
            .store
            .decide_device_request(request_id, true, now_ms())
            .await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `POST /v1/admin/device-requests/{requestId}/deny`.
pub async fn deny_device_request(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        state
            .store
            .decide_device_request(request_id, false, now_ms())
            .await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `GET /v1/admin/credentials`: issued CLI credentials, never token material.
pub async fn list_credentials(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    let credentials = state.store.list_admin_credentials().await?;
    Ok(Json(AdminCredentialListResponse { credentials }).into_response())
}

/// `DELETE /v1/admin/credentials/{credentialId}`: revoke another CLI credential.
pub async fn revoke_credential(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(credential_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = auth::require_admin(&state, &headers).await?;
    let own = caller
        .admin_credential()
        .and_then(AdminCredential::credential_id)
        .map(str::to_owned);
    run_bounded(state.clone(), async move {
        let event = state
            .store
            .revoke_admin_credential(credential_id, own, now_ms())
            .await?;
        state.publish_event(Some(event));
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `POST /v1/admin/web-token/rotate`: Admin CLI only; returns the new token once.
pub async fn rotate_web_token(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin_cli(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let (token, event) = state.store.rotate_web_admin_token(now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(RotateWebAdminTokenResponse {
            web_admin_token: token,
        })
        .into_response())
    })
    .await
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

/// Reject a state-changing request whose `Origin` is missing or not this Hub.
fn ensure_same_origin(headers: &HeaderMap) -> Result<(), ApiError> {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            ApiError::forbidden("a same-origin Origin header is required", "admin", "admin")
        })?;
    if origin_matches(origin, headers) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "the request origin does not match this Hub",
            "admin",
            "admin",
        ))
    }
}

/// Logout checks the `Origin` only when the browser sent one: a command-line client with
/// no cookie has nothing to protect.
fn ensure_same_origin_or_absent(headers: &HeaderMap) -> Result<(), ApiError> {
    match headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        None => Ok(()),
        Some(origin) if origin_matches(origin, headers) => Ok(()),
        Some(_) => Err(ApiError::forbidden(
            "the request origin does not match this Hub",
            "admin",
            "admin",
        )),
    }
}

/// Whether `origin` names this request's own scheme and authority.
fn origin_matches(origin: &str, headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let scheme = if request_is_https(headers) {
        "https"
    } else {
        "http"
    };
    myrlet_protocol::canonical_origin(origin)
        .is_some_and(|origin| origin == format!("{scheme}://{host}").to_lowercase())
}

/// Whether the request reached the Hub over HTTPS (directly or via a trusted proxy).
fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
}

/// The origin used to build Device Authorization verification URLs.
fn request_origin(state: &HubState, headers: &HeaderMap) -> String {
    let scheme = if request_is_https(headers) {
        "https"
    } else {
        "http"
    };
    match headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
    {
        Some(host) if !host.is_empty() && host.bytes().all(is_host_byte) => {
            format!("{scheme}://{host}")
        }
        _ => state.public_origin.clone(),
    }
}

/// Conservative check that a `Host` value cannot inject a URL section.
fn is_host_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
}

/// Middleware: a state-changing request that carries the Admin cookie must present a
/// matching same-origin `Origin`, so a cross-site form cannot drive the Admin API.
pub async fn same_origin_guard(
    State(_state): State<HubState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let method = request.method();
    let state_changing = !matches!(
        *method,
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    if !state_changing {
        return next.run(request).await;
    }
    let carries_cookie = request
        .headers()
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.contains(&format!("{WEB_ADMIN_COOKIE}=")));
    if !carries_cookie {
        return next.run(request).await;
    }
    match request
        .headers()
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        Some(origin) if origin_matches(origin, request.headers()) => next.run(request).await,
        _ => ApiError::forbidden(
            "a cookie-authenticated write requires a matching same-origin Origin",
            "admin",
            "admin",
        )
        .into_response(),
    }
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
