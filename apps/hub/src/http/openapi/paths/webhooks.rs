//! Admin outbound webhook connectivity test and recent delivery receipt operations.

use super::super::schema::ref_;
use super::{op, route};
use crate::http::openapi::yaml::Node;

pub(super) fn operations() -> Vec<(&'static str, &'static str, Node)> {
    vec![
        route(
            "/v1/webhook-deliveries",
            "GET",
            op(
                "listWebhookDeliveries",
                "Webhooks",
                "List recent outbound webhook delivery receipts",
            )
            .description(
                "Admin-only read of the bounded in-memory recent delivery receipts (at most 50), newest first. Receipts cover automatic fan-out deliveries and explicit `webhook.test` deliveries; they never include webhook secrets, request bodies, target URLs, or response bodies, and are cleared on Hub restart.",
            )
            .ok("WebhookDeliveryListResponse")
            .errors(&[401, 403, 408, 500, 503]),
        ),
        route(
            "/v1/webhooks/:id/test",
            "POST",
            op(
                "testWebhook",
                "Webhooks",
                "Send one explicit webhook.test event",
            )
            .description(
                "Admin-only synchronous connectivity test. Sends one `webhook.test` event to the configured webhook `id` (including a disabled entry) with the ordinary body shape, headers, optional HMAC-SHA256 signature, verified-TLS/no-proxy/no-redirect transport policy, and 10 s timeout. It makes exactly one attempt with no queue or retries and returns the target HTTP status code, elapsed latency, and a coarse error reason in a `200` response body; target failures are reported there with `error` set rather than as a Hub error.",
            )
            .path("id", "Outbound webhook identifier from `hub.yaml`.", ref_("WebhookId"))
            .ok("WebhookTestResponse")
            .errors(&[400, 401, 403, 404, 408, 500, 503]),
        ),
    ]
}
