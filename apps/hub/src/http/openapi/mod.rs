//! Deterministic OpenAPI 3.1 generation for the Hub HTTP API.

mod dto;
mod paths;
pub mod schema;
#[cfg(test)]
mod tests;
pub mod yaml;

use protocol::WEB_ADMIN_COOKIE;

use self::paths::error_response_components;
use self::schema::schemas;
use self::yaml::{map, map_owned, render, seq, string, Node};

/// Generate the complete OpenAPI 3.1 document as deterministic block YAML.
pub(crate) fn generate() -> String {
    render(&document())
}

fn document() -> Node {
    map(vec![
        ("openapi", string("3.1.0")),
        ("info", info()),
        ("servers", servers()),
        ("tags", tags()),
        ("paths", paths::paths()),
        ("components", components()),
    ])
}

fn info() -> Node {
    map(vec![
        ("title", string("Myrlet Hub HTTP API")),
        ("version", string(env!("CARGO_PKG_VERSION"))),
        ("license", map(vec![("name", string("MIT OR Apache-2.0"))])),
        (
            "description",
            string(
                "Wire contract for the Myrlet Hub HTTP API. Request and response JSON bodies use \
                 `camelCase`. Authenticated routes accept `Authorization: Bearer <token>` with an \
                 Admin CLI or Worker credential, or the `myrlet_admin` browser cookie issued by \
                 `POST /v1/auth/web/login`; cookie-authenticated writes require a matching \
                 same-origin `Origin` header. Coordinator writes require an `Idempotency-Key` \
                 header, and Worker writes require `Myrlet-Connection-Id`. Every failure returns \
                 the `ErrorResponse` envelope. Unsupported methods on a documented path return \
                 `405 MethodNotAllowed` with an `Allow` header. This document is generated from \
                 the route table and DTO schemas by `UPDATE_OPENAPI=1 cargo test -p hub --lib openapi`.",
            ),
        ),
    ])
}

fn servers() -> Node {
    seq(vec![map(vec![
        ("url", string("/")),
        (
            "description",
            string("Relative to the configured Hub origin."),
        ),
    ])])
}

fn tags() -> Node {
    let entries = [
        ("Health", "Unauthenticated liveness checks."),
        (
            "Authentication",
            "Web sign-in, browser sessions, and Admin CLI credential lifecycle.",
        ),
        (
            "Operations",
            "Snapshots, statistics, Prometheus metrics, and live invalidation streams.",
        ),
        (
            "Search",
            "Read-only full-text search over Tasks, Space Chat messages, and Coordinator Documents.",
        ),
        (
            "Tasks",
            "Task submission, reads, coordination, control, Rounds, Activity, and archives.",
        ),
        (
            "Worker",
            "Worker pairing, connection, claims, reporting, and Deliverable publication.",
        ),
        (
            "Workers",
            "Enrolled Worker inventory, trust decisions, attributes, and Hub trust settings.",
        ),
        (
            "Spaces",
            "Space catalog, explicit Worker grants, and Space Chat messages.",
        ),
        (
            "Schedules",
            "Standalone recurring or one-shot Task Schedules.",
        ),
        ("Prompts", "Scoped Hub, Space, Worker, and named Prompts."),
        ("Documents", "Coordinator-only Hub and Space Documents."),
        ("Roles", "Static Task Blueprint records."),
        ("Capabilities", "Admin-managed capability catalog."),
        (
            "Inbox",
            "Shared operator Inbox notices, decisions, answers, and read markers.",
        ),
        (
            "Webhooks",
            "Outbound webhook connectivity tests and in-memory recent delivery receipts.",
        ),
        (
            "MCP",
            "Opt-in Remote MCP Streamable HTTP and OAuth protected-resource metadata.",
        ),
    ];
    seq(entries
        .into_iter()
        .map(|(name, description)| {
            map(vec![
                ("name", string(name)),
                ("description", string(description)),
            ])
        })
        .collect())
}

fn components() -> Node {
    map(vec![
        ("securitySchemes", security_schemes()),
        ("responses", error_response_components()),
        ("schemas", map_owned(schemas())),
    ])
}

fn security_schemes() -> Node {
    map(vec![
        (
            "bearerAuth",
            map(vec![
                ("type", string("http")),
                ("scheme", string("bearer")),
                (
                    "description",
                    string(
                        "`Authorization: Bearer <token>` with an Admin CLI credential or a Worker \
                         credential. Worker-scoped reporting routes accept Worker credentials \
                         only; `POST /v1/admin/web-token/rotate` accepts an Admin CLI credential \
                         only.",
                    ),
                ),
            ]),
        ),
        (
            "adminCookie",
            map(vec![
                ("type", string("apiKey")),
                ("in", string("cookie")),
                ("name", string(WEB_ADMIN_COOKIE)),
                (
                    "description",
                    string(
                        "Opaque browser session cookie issued by `POST /v1/auth/web/login`. \
                         State-changing cookie-authenticated requests must also carry a matching \
                         same-origin `Origin` header.",
                    ),
                ),
            ]),
        ),
    ])
}
