//! Human and `--json` rendering for outbound webhook and dynamic MCP Events subscription
//! administration commands.

use std::io::{self, Write};

use protocol::{
    DeleteEventSubscriptionResponse, DeleteWebhookResponse, EventSubscriptionListResponse,
    WebhookDeliveryListResponse, WebhookListResponse, WebhookRecord, WebhookTestResponse,
};

use super::{optional, sanitize_terminal};

/// Print one explicit `webhook.test` outcome.
pub fn webhook_test<W: Write>(out: &mut W, response: &WebhookTestResponse) -> io::Result<()> {
    writeln!(
        out,
        "WebhookId: {}",
        sanitize_terminal(&response.webhook_id)
    )?;
    writeln!(out, "EventId: {}", sanitize_terminal(&response.event_id))?;
    writeln!(
        out,
        "StatusCode: {}",
        optional(response.status_code.as_ref())
    )?;
    writeln!(out, "LatencyMs: {}", response.latency_ms)?;
    writeln!(out, "Error: {}", optional(response.error.as_ref()))
}

/// Print the bounded recent webhook delivery receipts, newest first.
pub fn webhook_deliveries<W: Write>(
    out: &mut W,
    response: &WebhookDeliveryListResponse,
) -> io::Result<()> {
    if response.deliveries.is_empty() {
        return writeln!(out, "No recent webhook deliveries.");
    }
    writeln!(
        out,
        "EVENT-ID | WEBHOOK | EVENT-TYPE | HTTP-STATUS | ATTEMPTS | LATENCY-MS | TIMESTAMP-MS | ERROR"
    )?;
    for receipt in &response.deliveries {
        writeln!(
            out,
            "{} | {} | {} | {} | {} | {} | {} | {}",
            sanitize_terminal(&receipt.event_id),
            sanitize_terminal(&receipt.webhook_id),
            sanitize_terminal(&receipt.event_type),
            optional(receipt.status_code.as_ref()),
            receipt.attempts,
            receipt.latency_ms,
            receipt.timestamp_ms,
            optional(receipt.error.as_ref())
        )?;
    }
    Ok(())
}

/// Print the merged outbound webhook list with secrets redacted.
pub fn webhook_list<W: Write>(out: &mut W, response: &WebhookListResponse) -> io::Result<()> {
    if response.webhooks.is_empty() {
        return writeln!(out, "No webhooks.");
    }
    writeln!(
        out,
        "ID | SOURCE | ENABLED | EVENTS | SPACE | TASK | WORKER | SECRET | BEARER | URL"
    )?;
    for record in &response.webhooks {
        let events = record
            .events
            .iter()
            .map(|event| event.as_str())
            .collect::<Vec<_>>()
            .join(",");
        writeln!(
            out,
            "{} | {} | {} | {} | {} | {} | {} | {} | {} | {}",
            sanitize_terminal(&record.id),
            record.source.as_str(),
            record.enabled,
            sanitize_terminal(&events),
            record
                .space_id
                .as_ref()
                .map_or_else(|| "none".to_string(), |id| sanitize_terminal(id.as_str())),
            record
                .task_id
                .as_ref()
                .map_or_else(|| "none".to_string(), |id| sanitize_terminal(id.as_str())),
            record
                .worker_id
                .as_ref()
                .map_or_else(|| "none".to_string(), |id| sanitize_terminal(id.as_str())),
            record.has_secret,
            record.has_bearer_token,
            sanitize_terminal(&record.url)
        )?;
    }
    Ok(())
}

/// Print one sanitized webhook record.
pub fn webhook_record<W: Write>(out: &mut W, record: &WebhookRecord) -> io::Result<()> {
    let events = record
        .events
        .iter()
        .map(|event| event.as_str())
        .collect::<Vec<_>>()
        .join(",");
    writeln!(out, "Id: {}", sanitize_terminal(&record.id))?;
    writeln!(out, "Source: {}", record.source.as_str())?;
    writeln!(out, "Url: {}", sanitize_terminal(&record.url))?;
    writeln!(out, "Enabled: {}", record.enabled)?;
    writeln!(out, "Events: {}", sanitize_terminal(&events))?;
    writeln!(out, "SpaceId: {}", optional(record.space_id.as_ref()))?;
    writeln!(out, "TaskId: {}", optional(record.task_id.as_ref()))?;
    writeln!(out, "WorkerId: {}", optional(record.worker_id.as_ref()))?;
    writeln!(out, "HasSecret: {}", record.has_secret)?;
    writeln!(out, "HasBearerToken: {}", record.has_bearer_token)?;
    writeln!(
        out,
        "CreatedAtMs: {}",
        optional(record.created_at_ms.as_ref())
    )?;
    writeln!(
        out,
        "UpdatedAtMs: {}",
        optional(record.updated_at_ms.as_ref())
    )
}

/// Print the result of `delete webhook:<id>`.
pub fn webhook_removed<W: Write>(out: &mut W, response: &DeleteWebhookResponse) -> io::Result<()> {
    writeln!(out, "Id: {}", sanitize_terminal(&response.id))?;
    writeln!(out, "Removed: {}", response.removed)
}

/// Print sanitized dynamic MCP Events subscriptions.
pub fn event_subscription_list<W: Write>(
    out: &mut W,
    response: &EventSubscriptionListResponse,
) -> io::Result<()> {
    if response.subscriptions.is_empty() {
        return writeln!(out, "No event subscriptions.");
    }
    writeln!(
        out,
        "ID | PRINCIPAL | PRINCIPAL-ID | EVENT | FILTER | CALLBACK | EXPIRES-MS | REVOKED-MS"
    )?;
    for subscription in &response.subscriptions {
        let filter =
            serde_json::to_string(&subscription.filter).unwrap_or_else(|_| "{}".to_owned());
        writeln!(
            out,
            "{} | {} | {} | {} | {} | {} | {} | {}",
            sanitize_terminal(&subscription.id),
            subscription.principal_kind.as_str(),
            sanitize_terminal(&subscription.principal_id),
            sanitize_terminal(subscription.event_name.as_str()),
            sanitize_terminal(&filter),
            sanitize_terminal(&subscription.callback_url),
            subscription.expires_at_ms,
            optional(subscription.revoked_at_ms.as_ref())
        )?;
    }
    Ok(())
}

/// Print the result of `delete event-subscription:<id>`.
pub fn event_subscription_removed<W: Write>(
    out: &mut W,
    response: &DeleteEventSubscriptionResponse,
) -> io::Result<()> {
    writeln!(out, "Id: {}", sanitize_terminal(&response.id))?;
    writeln!(out, "Removed: {}", response.removed)
}
