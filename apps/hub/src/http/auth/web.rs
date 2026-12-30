//! Web UI authentication: the native same-origin login form and logout.
//!
//! The form submits the one shared Web login credential — a randomly generated Web Admin
//! Token or an operator-chosen passphrase. A successful login issues a separate opaque
//! random browser session; only that session value is ever placed in the `HttpOnly` cookie.

use std::future::Future;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{
    header::{CONTENT_TYPE, LOCATION},
    HeaderMap, HeaderValue, StatusCode,
};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use protocol::{HubEventEnvelope, WEB_ADMIN_COOKIE, WEB_ADMIN_COOKIE_MAX_AGE_SECONDS};

use crate::auth::web_cookie_token;
use crate::config::REQUEST_TIMEOUT_MS;
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

use super::origin::{ensure_same_origin, request_is_https};

/// Largest accepted Web login form body: one field with one credential.
const MAX_LOGIN_BODY_BYTES: usize = 8 * 1024;

/// Fixed, credential-free destination after a failed browser sign-in.
const LOGIN_FAILED_LOCATION: &str = "/?sign-in=failed";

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
    // outside the body read. Read the bounded form outside the global command pool: a slow
    // unauthenticated body must not consume Hub-wide command capacity while it waits.
    ensure_same_origin(&headers)?;
    require_form_content_type(&headers)?;
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let bytes = tokio::time::timeout(timeout, read_bounded(body, MAX_LOGIN_BODY_BYTES))
        .await
        .map_err(|_| ApiError::request_timeout())??;
    let form = std::str::from_utf8(&bytes)
        .map_err(|_| ApiError::bad_request("the login form is not valid UTF-8"))?;
    let submitted = form_field(form, "password")
        .ok_or_else(|| ApiError::bad_request("the login form must carry one `password` field"))?;
    // Read the stored verifier under normal command capacity before admitting costed work.
    let store = state.store.clone();
    let verifier = crate::http::run_bounded(state.clone(), async move {
        store
            .web_credential_verifier()
            .await
            .map_err(ApiError::from)
    })
    .await?;
    let Some(verifier) = verifier else {
        return Ok(login_failed());
    };
    // Fail fast at capacity, after the bounded body is parsed. Moving the owned permit into
    // the blocking closure ties it to the actual PBKDF2 work: cancelling the HTTP request
    // cannot release a slot while the detached derivation is still running.
    let permit = state
        .command_permits
        .clone()
        // Charge a quarter of the shared budget to bound concurrent derivations to four.
        .try_acquire_many_owned((crate::config::MAX_CONCURRENT_REQUESTS / 4) as u32)
        .map_err(|_| ApiError::service_unavailable())?;
    let expected = verifier.clone();
    let valid = tokio::time::timeout(
        timeout,
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            protocol::verify_web_credential(&expected, &submitted)
        }),
    )
    .await
    .map_err(|_| ApiError::request_timeout())?
    .map_err(|_| ApiError::internal())?;
    if !valid {
        return Ok(login_failed());
    }
    // The session is issued only if the stored credential is still the one just verified,
    // so a concurrent rotation cannot leave a live session behind.
    let store = state.store.clone();
    let session = crate::http::run_bounded(state, async move {
        store
            .create_web_admin_session(verifier, now_ms())
            .await
            .map_err(ApiError::from)
    })
    .await?;
    let Some(session) = session else {
        return Ok(login_failed());
    };
    let mut response = StatusCode::SEE_OTHER.into_response();
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_static("/"));
    if let Ok(cookie) = HeaderValue::from_str(&web_cookie(&session, secure, false)) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// Return the browser to the login page after a failed credential check.
///
/// The destination and marker are fixed, so the submitted credential never enters the URL,
/// the redirect target, or a log line.
fn login_failed() -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_static(LOGIN_FAILED_LOCATION));
    response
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
        let session = session.to_owned();
        let timestamp = now_ms();
        let delete_state = state.clone();
        // A failed server-side delete must not look like a successful logout: the cookie
        // would be cleared in the browser while a copied session row stayed valid. The
        // deletion runs to completion after a response timeout so a committed delete still
        // publishes its invalidation event.
        delete_and_invalidate(
            &state,
            Duration::from_millis(REQUEST_TIMEOUT_MS),
            move || async move {
                let (_, event) = delete_state
                    .store
                    .delete_web_admin_session(session, timestamp)
                    .await?;
                Ok(event)
            },
        )
        .await?;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(cookie) = HeaderValue::from_str(&web_cookie("", secure, true)) {
        response
            .headers_mut()
            .append(axum::http::header::SET_COOKIE, cookie);
    }
    Ok(response)
}
/// Delete one browser session and publish its invalidation event even if the HTTP
/// response times out after the SQLite delete committed.
///
/// The command runs in its own task holding the command permit until it actually finishes,
/// so a timeout returns 408 without cancelling the post-commit event publication.
async fn delete_and_invalidate<F, Fut>(
    state: &HubState,
    timeout: Duration,
    delete: F,
) -> Result<(), ApiError>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = Result<Option<HubEventEnvelope>, store::StoreError>> + Send + 'static,
{
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    let task_state = state.clone();
    let task = tokio::spawn(async move {
        let _permit = permit;
        let event = delete().await.map_err(ApiError::from)?;
        // Reuse the existing Web-session invalidation so streams authenticated by this
        // session revalidate and close now, rather than waiting for the periodic safety
        // tick. Streams belonging to other browser sessions revalidate successfully and keep
        // running.
        task_state.publish_event(event);
        Ok::<(), ApiError>(())
    });
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(ApiError::internal()),
        Err(_) => Err(ApiError::request_timeout()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use protocol::MyrletHome;
    use tokio::sync::oneshot;

    use crate::config::HubConfig;

    fn state() -> HubState {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
        };
        HubState::new(config, Arc::new(store::HubStore::open_in_memory().unwrap()))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_timed_out_logout_still_publishes_the_invalidation_after_commit() {
        let state = state();
        let mut events = state.events.subscribe();
        let (release, wait) = oneshot::channel();
        let request = tokio::spawn({
            let state = state.clone();
            async move {
                delete_and_invalidate(&state, Duration::from_millis(30), move || async move {
                    let _ = wait.await;
                    Ok(Some(HubEventEnvelope {
                        kind: "admin.web_token_changed".to_string(),
                        created_at_ms: 1,
                        payload: serde_json::json!({}),
                    }))
                })
                .await
            }
        });
        let error = request.await.unwrap().expect_err("the response times out");
        assert_eq!(
            error.status(),
            axum::http::StatusCode::REQUEST_TIMEOUT,
            "a slow delete still answers 408"
        );
        assert!(
            events.try_recv().is_err(),
            "the delete has not committed yet"
        );
        release.send(()).unwrap();
        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("the detached command finishes")
            .expect("the invalidation event is published");
        assert_eq!(event.event().kind, "admin.web_token_changed");
    }
}
