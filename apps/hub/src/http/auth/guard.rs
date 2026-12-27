//! Middleware that refuses a cookie-authenticated cross-site write.

use axum::extract::State;
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::state::HubState;

use super::origin::origin_matches;

/// Middleware: a state-changing request that carries the Admin cookie must present a
/// matching same-origin `Origin`, so a cross-site form cannot drive the Admin API.
///
/// Login and logout are exempt from this cookie-write guard because each handler enforces
/// the same same-origin `Origin` check directly (missing or mismatched both refused). Login
/// establishes the cookie, so a stale or rotated cookie must not block a fresh sign-in; logout
/// only clears one browser's cookie and grants nothing.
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
    if !state_changing
        || matches!(
            request.uri().path(),
            "/v1/auth/web/login" | "/v1/auth/web/logout"
        )
    {
        return next.run(request).await;
    }
    // Match exactly the cookie parser used by authentication, including whitespace.
    if crate::auth::web_cookie_token(request.headers()).is_none() {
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

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::middleware;
    use axum::routing::post;
    use axum::Router;

    async fn ok() -> &'static str {
        "ok"
    }

    fn app() -> Router {
        let state = crate::state::HubState::new(
            crate::config::HubConfig {
                bind_addr: "127.0.0.1:0".parse().unwrap(),
                home: protocol::MyrletHome::resolve(Some(
                    &tempfile::tempdir().unwrap().path().join("home"),
                ))
                .unwrap(),
                shutdown_timeout_ms: 1_000,
                ui_enabled: false,
                archive_retention_days: None,
                webhooks: Vec::new(),
                mcp: Default::default(),
            },
            std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
        );
        Router::new()
            .route("/v1/auth/web/login", post(ok))
            .route("/v1/auth/web/logout", post(ok))
            .route("/v1/capabilities", post(ok))
            .layer(middleware::from_fn_with_state(
                state,
                super::same_origin_guard,
            ))
    }

    async fn status(app: Router, path: &str, origin: Option<&str>, cookie: bool) -> StatusCode {
        let mut request = Request::builder().method("POST").uri(path);
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        if cookie {
            request = request.header("cookie", "myrlet_admin=abc");
        }
        let request = request.body(Body::empty()).unwrap();
        use tower::ServiceExt;
        app.oneshot(request).await.expect("the guard runs").status()
    }

    #[tokio::test]
    async fn a_cross_origin_cookie_write_is_refused() {
        let status = status(
            app(),
            "/v1/capabilities",
            Some("https://evil.example"),
            true,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn every_session_cookie_accepted_by_auth_requires_an_origin() {
        use tower::ServiceExt;
        let request = Request::post("/v1/capabilities")
            .header("cookie", "other=x; myrlet_admin =session")
            .body(Body::empty())
            .unwrap();
        assert!(crate::auth::web_cookie_token(request.headers()).is_some());
        let response = app().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_write_without_a_cookie_is_not_guarded() {
        let status = status(app(), "/v1/capabilities", None, false).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn login_and_logout_are_exempt_from_the_guard() {
        for path in ["/v1/auth/web/login", "/v1/auth/web/logout"] {
            let cross = status(app(), path, Some("https://evil.example"), true).await;
            assert_eq!(cross, StatusCode::OK, "{path}");
            let missing = status(app(), path, None, true).await;
            assert_eq!(missing, StatusCode::OK, "{path} without Origin");
        }
    }
}
