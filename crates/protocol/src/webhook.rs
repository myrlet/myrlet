//! Webhook administration wire types: the explicit connectivity test response and the
//! bounded in-memory recent delivery receipt projection (`webhooks.md`).
//!
//! A receipt carries delivery metadata and a coarse error reason only. It never contains a
//! webhook secret, request body, target URL, or response body.

use serde::{Deserialize, Serialize};

/// Maximum webhook identifier length in characters (`[a-z0-9][a-z0-9._-]*`).
pub const MAX_WEBHOOK_ID_CHARS: usize = 64;
/// Synthetic event name sent only by the explicit Admin connectivity test.
pub const WEBHOOK_TEST_EVENT: &str = "webhook.test";

/// Whether `raw` is a valid `hub.yaml` webhook identifier.
pub fn is_webhook_id(raw: &str) -> bool {
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    raw.chars().count() <= MAX_WEBHOOK_ID_CHARS
        && chars.all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
}

/// `POST /v1/webhooks/{id}/test` response.
///
/// A target non-2xx, redirect, timeout, or transport failure is reported in this body with
/// `error` set; `statusCode` is `null` when no HTTP response was received.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookTestResponse {
    pub webhook_id: String,
    pub event_id: String,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// One completed webhook delivery outcome kept in the bounded in-memory recent-delivery
/// ring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDeliveryReceipt {
    pub event_id: String,
    pub webhook_id: String,
    pub event_type: String,
    /// HTTP status of the final attempt, or `null` when no response was received.
    pub status_code: Option<u16>,
    /// Attempts made for this delivery (1..=4; an explicit test makes 1).
    pub attempts: u32,
    /// Wall-clock milliseconds from the first attempt start through the recorded outcome,
    /// including retry delays.
    pub latency_ms: u64,
    /// Completion time when the outcome was recorded, in Unix milliseconds.
    pub timestamp_ms: i64,
    /// Coarse failure reason, or `null` on a 2xx outcome.
    pub error: Option<String>,
}

/// `GET /v1/webhook-deliveries` response, newest first, at most 50 receipts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDeliveryListResponse {
    pub deliveries: Vec<WebhookDeliveryReceipt>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_ids_follow_the_hub_yaml_rule() {
        for valid in ["ops", "ops-alerts", "local_test", "a.b-c", "0"] {
            assert!(is_webhook_id(valid), "{valid}");
        }
        for invalid in [
            "", "Ops", "-ops", ".ops", "ops/name", "ops name", "ops\n", "é",
        ] {
            assert!(!is_webhook_id(invalid), "{invalid:?}");
        }
        assert!(is_webhook_id(&"a".repeat(MAX_WEBHOOK_ID_CHARS)));
        assert!(!is_webhook_id(&"a".repeat(MAX_WEBHOOK_ID_CHARS + 1)));
    }

    #[test]
    fn responses_use_camel_case_and_explicit_nulls() {
        let test = WebhookTestResponse {
            webhook_id: "ops-alerts".into(),
            event_id: "evt_abc".into(),
            status_code: None,
            latency_ms: 12,
            error: Some("timed out".into()),
        };
        assert_eq!(
            serde_json::to_value(&test).unwrap(),
            serde_json::json!({
                "webhookId": "ops-alerts",
                "eventId": "evt_abc",
                "statusCode": null,
                "latencyMs": 12,
                "error": "timed out"
            })
        );

        let receipt = WebhookDeliveryReceipt {
            event_id: "evt_abc".into(),
            webhook_id: "ops-alerts".into(),
            event_type: WEBHOOK_TEST_EVENT.into(),
            status_code: Some(200),
            attempts: 1,
            latency_ms: 9,
            timestamp_ms: 1_700_000_000_000,
            error: None,
        };
        let list = WebhookDeliveryListResponse {
            deliveries: vec![receipt],
        };
        assert_eq!(
            serde_json::to_value(&list).unwrap()["deliveries"][0],
            serde_json::json!({
                "eventId": "evt_abc",
                "webhookId": "ops-alerts",
                "eventType": "webhook.test",
                "statusCode": 200,
                "attempts": 1,
                "latencyMs": 9,
                "timestampMs": 1_700_000_000_000_i64,
                "error": null
            })
        );
    }
}
