//! Human and `--json` rendering for outbound webhook administration commands.

use std::io::{self, Write};

use protocol::{WebhookDeliveryListResponse, WebhookTestResponse};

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
        "EVENT-ID | WEBHOOK | EVENT-TYPE | STATUS | ATTEMPTS | LATENCY-MS | TIMESTAMP-MS | ERROR"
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
