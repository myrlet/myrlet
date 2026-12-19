//! Outbound webhook connectivity test and recent delivery receipt schemas.

use super::super::yaml::Node;
use super::{
    array_of, describe, int64, named, nullable_string, nullable_uint32, object, patterned, ref_,
    uint32, uint64, Schema,
};

pub fn schemas() -> Vec<Schema> {
    vec![
        named(
            "WebhookDeliveryListResponse",
            webhook_delivery_list_response(),
        ),
        named("WebhookDeliveryReceipt", webhook_delivery_receipt()),
        named("WebhookTestResponse", webhook_test_response()),
    ]
}

fn webhook_test_response() -> Node {
    object(
        &[
            "webhookId",
            "eventId",
            "statusCode",
            "latencyMs",
            "error",
        ],
        &[
            ("webhookId", ref_("WebhookId")),
            ("eventId", event_id()),
            (
                "statusCode",
                describe(
                    nullable_uint32(),
                    "Target HTTP status code from the single attempt; `null` when no HTTP response was received.",
                ),
            ),
            (
                "latencyMs",
                describe(
                    uint64(),
                    "Elapsed wall-clock milliseconds of the single attempt.",
                ),
            ),
            (
                "error",
                describe(
                    nullable_string(),
                    "Coarse failure reason (`non-2xx response`, `redirect refused`, `timed out`, or `request failed`), or `null` on a 2xx outcome.",
                ),
            ),
        ],
    )
}

fn webhook_delivery_receipt() -> Node {
    object(
        &[
            "eventId",
            "webhookId",
            "eventType",
            "statusCode",
            "attempts",
            "latencyMs",
            "timestampMs",
            "error",
        ],
        &[
            ("eventId", event_id()),
            ("webhookId", ref_("WebhookId")),
            (
                "eventType",
                describe(
                    super::string_schema(),
                    "Event name (`task.failed`, …, or `webhook.test` for an explicit test).",
                ),
            ),
            (
                "statusCode",
                describe(
                    nullable_uint32(),
                    "HTTP status of the final attempt, or `null` when no response was received.",
                ),
            ),
            (
                "attempts",
                describe(
                    uint32(),
                    "Attempts made for this delivery (1-4; an explicit test makes 1).",
                ),
            ),
            (
                "latencyMs",
                describe(
                    uint64(),
                    "Wall-clock milliseconds from the first attempt start through the recorded outcome, including retry delays.",
                ),
            ),
            (
                "timestampMs",
                describe(
                    int64(),
                    "Completion time when the outcome was recorded, in Unix milliseconds.",
                ),
            ),
            (
                "error",
                describe(
                    nullable_string(),
                    "Coarse failure reason, or `null` on a 2xx outcome. Never includes a secret, request body, URL, or response body.",
                ),
            ),
        ],
    )
}

fn webhook_delivery_list_response() -> Node {
    object(
        &["deliveries"],
        &[(
            "deliveries",
            describe(
                array_of(ref_("WebhookDeliveryReceipt")),
                "Most recent completed delivery receipts, newest first, at most 50; cleared on Hub restart.",
            ),
        )],
    )
}

fn event_id() -> Node {
    patterned(
        "^evt_[0-9a-f]{32}$",
        "Stable event occurrence identifier: `evt_` followed by 32 lowercase hex characters.",
    )
}
