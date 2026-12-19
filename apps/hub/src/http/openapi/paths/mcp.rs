//! Remote MCP Streamable HTTP and OAuth protected-resource metadata operations.

use super::super::schema::{array_of, describe, json_value, object, string_schema};
use super::{op, route};
use crate::http::openapi::yaml::Node;

pub(super) fn operations() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        route(
            "/.well-known/oauth-protected-resource",
            "GET",
            op(
                "getOAuthProtectedResourceMetadata",
                "MCP",
                "Read Remote MCP OAuth protected-resource metadata",
            )
            .description(
                "Unauthenticated RFC 9728 protected-resource metadata, served only when Remote MCP is enabled with `mcp.oauth` configured. Returns `resource` (`mcp.oauth.publicResourceUrl`), `authorization_servers` (`[mcp.oauth.issuer]`), and `bearer_methods_supported: [\"header\"]`. Returns `404 NotFound` when Remote MCP is disabled or OAuth is not configured.",
            )
            .public()
            .ok_json_node(
                "RFC 9728 protected-resource metadata.",
                describe(
                    object(
                        &["resource", "authorization_servers", "bearer_methods_supported"],
                        &[
                            (
                                "resource",
                                describe(
                                    string_schema(),
                                    "Protected resource identifier configured as `mcp.oauth.publicResourceUrl`.",
                                ),
                            ),
                            (
                                "authorization_servers",
                                array_of(describe(
                                    string_schema(),
                                    "Configured OAuth issuer (`mcp.oauth.issuer`).",
                                )),
                            ),
                            (
                                "bearer_methods_supported",
                                array_of(describe(
                                    string_schema(),
                                    "Supported bearer presentation method; always `header`.",
                                )),
                            ),
                        ],
                    ),
                    "RFC 9728 protected-resource metadata for the Hub Remote MCP endpoint.",
                ),
            )
            .errors(&[404, 500, 503]),
        ),
        route(
            "/mcp",
            "POST",
            op(
                "postMcp",
                "MCP",
                "Send one Remote MCP JSON-RPC message",
            )
            .description(
                "Opt-in Remote MCP Streamable HTTP endpoint (stateless, JSON responses). Accepts a JSON-RPC 2.0 request, notification, or batch: `initialize`, `notifications/initialized`, `ping`, `tools/list`, and `tools/call`. Notifications return `202 Accepted` with no body; requests return `application/json`. The optional `MCP-Protocol-Version` header must name a supported revision (`2024-11-05`, `2025-03-26`, `2025-06-18`) or the request is `400 BadRequest`. Authentication is an OAuth 2.1 Bearer JWT verified against the configured issuer/JWKS and strict subject/email allowlist, an Admin CLI bearer when `mcp.allowAdminToken` is true, or a Worker credential when that Worker has no live WSS connection (a live WSS connection rejects Worker-tool requests with `409 StaleWrite`); missing or invalid tokens return `401 Unauthorized` with `WWW-Authenticate: Bearer resource_metadata=\"<publicResourceUrl>/.well-known/oauth-protected-resource\"`. `mcp.mode` (`read_only`, `light_actions`, `full`) hides disallowed tools from `tools/list` and rejects disallowed `tools/call` with a JSON-RPC error. Worker credentials see only Worker-execution tools; Admin/OAuth callers never see them. Returns `404 NotFound` when `mcp.enabled` is false.",
            )
            .bearer()
            .optional_header(
                "MCP-Protocol-Version",
                "Negotiated MCP protocol revision; an unsupported value is `400 BadRequest`.",
                string_schema(),
            )
            .json_body_node(
                "JSON-RPC 2.0 request, notification, or batch object.",
                json_value(),
            )
            .ok_json_node(
                "JSON-RPC 2.0 response object or batch array.",
                json_value(),
            )
            .accepted("The input contained only notifications or responses; no response body is returned.")
            .errors(&[400, 401, 404, 408, 413, 500, 503]),
        ),
        route(
            "/mcp",
            "GET",
            op(
                "getMcp",
                "MCP",
                "Reject server-initiated Remote MCP SSE streams",
            )
            .description(
                "Stateless Remote MCP exposes no server-initiated SSE stream; when Remote MCP is enabled this method returns `405 MethodNotAllowed` with `Allow: POST`. Returns `404 NotFound` when Remote MCP is disabled.",
            )
            .public()
            .response_node(405, "Method not allowed; stateless Remote MCP uses POST only (`Allow: POST`).")
            .errors(&[404, 500, 503]),
        ),
        route(
            "/mcp",
            "DELETE",
            op(
                "deleteMcp",
                "MCP",
                "Reject Remote MCP session termination",
            )
            .description(
                "Stateless Remote MCP has no server-side session to terminate; when Remote MCP is enabled this method returns `405 MethodNotAllowed` with `Allow: POST`. Returns `404 NotFound` when Remote MCP is disabled.",
            )
            .public()
            .response_node(405, "Method not allowed; stateless Remote MCP uses POST only (`Allow: POST`).")
            .errors(&[404, 500, 503]),
        ),
    ]
}
