//! Health, authentication, Admin credentials, and operations/observability operations.

use super::super::schema::{describe, object, ref_, string_schema, uint64};
use super::{op, route};
use crate::http::openapi::yaml::Node;

const LOGIN_FORM_FIELD: &str = "password";

pub(super) fn operations() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        route(
            "/v1/health",
            "GET",
            op("getHealth", "Health", "Check Hub liveness")
                .description(
                    "Unauthenticated liveness probe returning `{ \"status\": \"ok\" }` while the Hub is serving.",
                )
                .public()
                .ok("HealthResponse")
                .errors(&[500]),
        ),
        route(
            "/v1/auth/web/login",
            "POST",
            op("webLogin", "Authentication", "Sign in to the embedded Web UI")
                .description(
                    "Public same-origin native form login. Requires a matching `Origin` and `application/x-www-form-urlencoded`, then returns `303 See Other` to `/` with a fresh HttpOnly `myrlet_admin` session cookie on success, or to `/?sign-in=failed` without a cookie on failure. The submitted credential is never echoed or logged.",
                )
                .public()
                .origin()
                .form_body(login_form_schema())
                .redirect_with_cookie(
                    "A valid credential redirects to `/` with a new browser session cookie; an absent or invalid credential redirects to `/?sign-in=failed` without a cookie.",
                )
                .errors(&[400, 403, 404, 408, 413, 500, 503]),
        ),
        route(
            "/v1/auth/web/logout",
            "POST",
            op("webLogout", "Authentication", "Sign out of the embedded Web UI")
                .description(
                    "Public same-origin logout. Enforces a matching `Origin`, ends the presented browser session server-side when present, and clears the `myrlet_admin` cookie with an expired value. It does not rotate or revoke the shared Web login credential.",
                )
                .public()
                .origin()
                .no_content_with_cookie(
                    "The presented browser session is ended and the `myrlet_admin` cookie is expired.",
                )
                .errors(&[403, 408, 500, 503]),
        ),
        route(
            "/v1/admin/credentials",
            "GET",
            op(
                "listAdminCredentials",
                "Authentication",
                "List Admin CLI credentials",
            )
            .description(
                "Admin-only. Lists issued per-device Admin CLI credentials without token material. `currentCredentialId` names the authenticating CLI credential and is omitted for a Web Admin cookie.",
            )
            .ok("AdminCredentialListResponse")
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/admin/credentials",
            "POST",
            op(
                "issueAdminCredential",
                "Authentication",
                "Issue an Admin CLI credential",
            )
            .description(
                "Admin-only. Issues one new per-device Admin CLI credential and returns its secret once as `201`; only its SHA-256 verifier is stored. Cookie-authenticated writes require a matching same-origin `Origin`.",
            )
            .created("IssueAdminCredentialResponse")
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/admin/credentials/:credential_id",
            "DELETE",
            op(
                "revokeAdminCredential",
                "Authentication",
                "Revoke an Admin CLI credential",
            )
            .description(
                "Admin-only. Revokes another Admin CLI credential and returns `204`; attempting to revoke the credential authenticating the request returns `403 CannotRevokeOwnCredential`.",
            )
            .path(
                "credential_id",
                "Admin CLI credential identifier (`adm_` plus 32 lowercase hex characters).",
                ref_("AdminCredentialId"),
            )
            .no_content()
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
        route(
            "/v1/admin/web-token/rotate",
            "POST",
            op(
                "rotateWebAdminToken",
                "Authentication",
                "Rotate the shared Web Admin Token",
            )
            .description(
                "Admin CLI bearer only; the Web Admin cookie is refused with `403`. Replaces the shared Web login credential with a fresh random Web Admin Token, deletes every browser session, and returns the new token once. Returns `409 WebAdminTokenNotProvisioned` when no shared credential exists.",
            )
            .bearer()
            .ok("RotateWebAdminTokenResponse")
            .errors(&[401, 403, 409, 500, 503]),
        ),
        route(
            "/v1/snapshot",
            "GET",
            op(
                "getSnapshot",
                "Operations",
                "Read the bounded global Hub snapshot",
            )
            .description(
                "Owner/Admin global read of Worker inventory, bounded Task summaries, claims, and metrics. A Worker-tier credential receives `403`.",
            )
            .ok("GlobalSnapshot")
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/stats",
            "GET",
            op(
                "getStats",
                "Operations",
                "Read Hub operations statistics",
            )
            .description(
                "Owner/Admin read-only overview: online/offline Worker counts, Task counts by status, and queued backlog observations.",
            )
            .ok("StatsResponse")
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/stats/usage",
            "GET",
            op(
                "getUsageStats",
                "Operations",
                "Read usage and latency statistics",
            )
            .description(
                "Owner/Admin read-only usage and latency aggregation over a Space and/or Task-creation-time cohort. Computed from existing rows with no counter state.",
            )
            .query(
                "spaceId",
                "Optional Space cohort filter. A syntactically valid unknown Space yields an empty cohort.",
                ref_("SpaceId"),
            )
            .query(
                "since",
                "Optional positive duration (`500ms`, `45s`, `30m`, `24h`, `7d`, `2w`) or RFC3339 timestamp resolved against the Hub clock.",
                string_schema(),
            )
            .ok("UsageStatsResponse")
            .errors(&[400, 401, 403, 408, 500, 503]),
        ),
        route(
            "/metrics",
            "GET",
            op(
                "getMetrics",
                "Operations",
                "Read Prometheus metrics",
            )
            .description(
                "Owner/Admin read-only Prometheus text exposition with bounded labels and no credential, Task, Worker, or filesystem material.",
            )
            .ok_text(
                "text/plain; version=0.0.4; charset=utf-8",
                "Prometheus text exposition (`200 OK`).",
            )
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/events",
            "GET",
            op(
                "streamEvents",
                "Operations",
                "Subscribe to live invalidations",
            )
            .description(
                "Owner/Admin live invalidation stream as Server-Sent Events. Each event names its `kind` and carries a JSON `HubStreamEvent` (the envelope plus monotonic `eventSeq` and `epochId`) as its data payload. Optional `after_event` replays `(after_event, latest]` in order from a bounded 2,000-event ring before continuing live; optional `epoch` requires that replay cursor to belong to the same Hub process epoch. An evicted cursor, future cursor, or epoch mismatch emits one `resyncRequired` event instead of replay. Without `after_event`, only live events are delivered. Unknown or duplicate query parameters and `Last-Event-ID` are rejected with `400 InvalidInput`; reconnect should refresh the snapshot or resume with `after_event` and `epoch`.",
            )
            .query(
                "after_event",
                "Last eventSeq already observed; replays newer retained events before the live stream.",
                uint64(),
            )
            .query(
                "epoch",
                "EpochId the `after_event` cursor belongs to; requires `after_event` and mismatches emit `resyncRequired`.",
                string_schema(),
            )
            .ok_event_stream(
                "text/event-stream",
                "Server-Sent Events stream of positioned Hub events; each `data:` payload is a `HubStreamEvent` JSON object.",
            )
            .errors(&[400, 401, 403, 408, 500, 503]),
        ),
    ]
}

fn login_form_schema() -> Node {
    describe(
        object(
            &[LOGIN_FORM_FIELD],
            &[(LOGIN_FORM_FIELD, string_schema())],
        ),
        "Native same-origin login form with one credential field carrying the shared Web login credential (random Web Admin Token or operator-chosen passphrase).",
    )
}
