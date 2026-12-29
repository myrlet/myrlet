//! Per-target delivery attempts, retry backoff, dynamic subscription checks, and receipts.

use std::sync::Arc;
use std::time::{Duration, Instant};

use protocol::{
    EventOccurrence, EventPrincipalKind, WebhookDeliveryReceipt, WEBHOOK_ID_HEADER,
    WEBHOOK_SIGNATURE_HEADER, WEBHOOK_TIMESTAMP_HEADER,
};
use store::StoredSubscription;

use super::transport::{self, DestinationError};
use super::{elapsed_ms, signature_header, AttemptOutcome, Webhook, Webhooks};
use crate::mcp::config::allows_principal;
use crate::mcp::events::callback::{CallbackError, SignedCallbackHeaders};

impl Webhooks {
    pub(super) async fn deliver_static(
        self: &Arc<Self>,
        webhook: &Webhook,
        occurrence: &EventOccurrence,
        body: &[u8],
    ) {
        let event_name = occurrence.data.event_name();
        let attempts_total = self.timing.retry_delays_ms.len() + 1;
        let mut made = 0u32;
        let mut started: Option<Instant> = None;
        let mut outcome = AttemptOutcome::transport();
        for attempt in 0..attempts_total {
            let Ok(permit) = self.in_flight.clone().acquire_owned().await else {
                return;
            };
            if started.is_none() {
                started = Some(Instant::now());
            }
            made += 1;
            let timestamp_secs = protocol::now_ms().max(0) / 1_000;
            outcome = self
                .attempt_static(webhook, &occurrence.event_id, body, timestamp_secs)
                .await;
            drop(permit);
            if outcome.error.is_none() || !outcome.retryable {
                break;
            }
            self.wait_before_retry(attempt).await;
        }
        let latency_ms = started.map(elapsed_ms).unwrap_or(0);
        self.record_receipt(
            occurrence.event_id.clone(),
            webhook.id.clone(),
            event_name.as_str().to_owned(),
            made,
            outcome,
            latency_ms,
        );
        if let Some(reason) = outcome.error {
            tracing::warn!(
                webhook = %webhook.id,
                event = event_name.as_str(),
                event_id = %occurrence.event_id,
                attempts = made,
                reason,
                "outbound webhook delivery failed"
            );
        }
    }

    pub(super) async fn attempt_static(
        &self,
        webhook: &Webhook,
        event_id: &str,
        body: &[u8],
        timestamp_secs: i64,
    ) -> AttemptOutcome {
        let timeout = Duration::from_millis(self.timing.timeout_ms);
        tokio::time::timeout(
            timeout,
            self.attempt_static_bounded(webhook, event_id, body, timestamp_secs, timeout),
        )
        .await
        .unwrap_or_else(|_| AttemptOutcome::timeout())
    }

    async fn attempt_static_bounded(
        &self,
        webhook: &Webhook,
        event_id: &str,
        body: &[u8],
        timestamp_secs: i64,
        timeout: Duration,
    ) -> AttemptOutcome {
        let Ok(local_client) = &self.local_client else {
            return AttemptOutcome::terminal_transport();
        };
        let (url, client) = match transport::client_for(&webhook.url, local_client) {
            Ok(found) => found,
            Err(error) => return destination_error_outcome(error),
        };
        let mut request = client
            .post(url)
            .timeout(timeout)
            .header("Content-Type", "application/json")
            .header(WEBHOOK_ID_HEADER, event_id)
            .header(WEBHOOK_TIMESTAMP_HEADER, timestamp_secs.to_string())
            .body(body.to_vec());
        if let Some(token) = &webhook.bearer_token {
            let Some(header) = bearer_header(token.bytes()) else {
                return AttemptOutcome::terminal_transport();
            };
            request = request.header(reqwest::header::AUTHORIZATION, header);
        }
        if let Some(secret) = &webhook.secret {
            request = request.header(
                WEBHOOK_SIGNATURE_HEADER,
                signature_header(secret.bytes(), event_id, timestamp_secs, body),
            );
        }
        for (name, value) in &webhook.headers {
            let (Ok(name), Ok(mut value)) = (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                reqwest::header::HeaderValue::from_bytes(value.bytes()),
            ) else {
                return AttemptOutcome::terminal_transport();
            };
            value.set_sensitive(true);
            request = request.header(name, value);
        }
        match request.send().await {
            Ok(response) => AttemptOutcome::status(response.status().as_u16()),
            Err(error) if error.is_timeout() => AttemptOutcome::timeout(),
            Err(_) => AttemptOutcome::transport(),
        }
    }

    pub(super) async fn deliver_dynamic(
        self: &Arc<Self>,
        subscription_id: &str,
        occurrence: &EventOccurrence,
        body: &[u8],
    ) {
        let event_name = occurrence.data.event_name();
        let attempts_total = self.timing.retry_delays_ms.len() + 1;
        let mut made = 0u32;
        let mut started: Option<Instant> = None;
        let mut outcome = AttemptOutcome::transport();
        for attempt in 0..attempts_total {
            // A subscription or its principal can be revoked while waiting for a slot.
            // Never carry a prior authorization decision or signing key across that wait.
            let Ok(permit) = self.in_flight.clone().acquire_owned().await else {
                return;
            };
            let loaded = match self
                .store
                .mcp_event_subscription_with_key(subscription_id.to_owned())
                .await
            {
                Ok(loaded) => loaded,
                Err(error) => {
                    tracing::warn!(%error, "MCP Events subscription load failed");
                    self.finish_suppressed(occurrence, subscription_id, made, started, outcome);
                    return;
                }
            };
            let Some((subscription, signing_key)) = loaded else {
                self.finish_suppressed(occurrence, subscription_id, made, started, outcome);
                return;
            };
            if !self.principal_authorized(&subscription).await {
                self.finish_suppressed(occurrence, subscription_id, made, started, outcome);
                return;
            }
            let now_ms = protocol::now_ms();
            if !subscription.is_active(now_ms) {
                self.finish_suppressed(occurrence, subscription_id, made, started, outcome);
                return;
            }
            let Some(signing_key) = signing_key else {
                tracing::warn!(
                    subscription = %subscription.id,
                    event = event_name.as_str(),
                    "MCP Events signing key is unavailable; delivery dropped"
                );
                self.finish_suppressed(occurrence, subscription_id, made, started, outcome);
                return;
            };
            if started.is_none() {
                started = Some(Instant::now());
            }
            made += 1;
            let timestamp_secs = now_ms.max(0) / 1_000;
            let headers = SignedCallbackHeaders {
                webhook_id: occurrence.event_id.clone(),
                webhook_timestamp: timestamp_secs.to_string(),
                webhook_signature: signing_key.signature_header(
                    &occurrence.event_id,
                    timestamp_secs,
                    body,
                ),
                subscription_id: subscription.id.clone(),
            };
            let attempt_outcome = match self
                .callback
                .post(
                    &subscription.callback_url,
                    &headers,
                    body,
                    false,
                    Duration::from_millis(self.timing.timeout_ms),
                )
                .await
            {
                Ok(response) => AttemptOutcome::status(response.status),
                Err(error) => classify_callback_error(error),
            };
            drop(permit);
            outcome = attempt_outcome;
            if outcome.error.is_none() || !outcome.retryable {
                break;
            }
            self.wait_before_retry(attempt).await;
        }
        self.finish_suppressed(occurrence, subscription_id, made, started, outcome);
    }

    async fn principal_authorized(&self, subscription: &StoredSubscription) -> bool {
        if !self.mcp.enabled {
            return false;
        }
        let Ok(runtime) = self
            .store
            .load_runtime_settings(self.mcp.runtime_defaults())
            .await
        else {
            return false;
        };
        match subscription.principal_kind {
            EventPrincipalKind::Admin => {
                runtime.mcp_allow_admin_token.value
                    && self
                        .store
                        .admin_credential_exists(subscription.principal_id.clone())
                        .await
                        .unwrap_or(false)
            }
            EventPrincipalKind::OAuth => {
                self.mcp.oauth.is_some()
                    && allows_principal(
                        &subscription.principal_id,
                        &runtime.mcp_oauth_allowed_subjects.value,
                        &runtime.mcp_oauth_allowed_emails.value,
                    )
            }
        }
    }

    fn finish_suppressed(
        &self,
        occurrence: &EventOccurrence,
        subscription_id: &str,
        made: u32,
        started: Option<Instant>,
        outcome: AttemptOutcome,
    ) {
        if made == 0 {
            return;
        }
        let latency_ms = started.map(elapsed_ms).unwrap_or(0);
        self.record_receipt(
            occurrence.event_id.clone(),
            subscription_id.to_owned(),
            occurrence.data.event_name().as_str().to_owned(),
            made,
            outcome,
            latency_ms,
        );
        if let Some(reason) = outcome.error {
            tracing::warn!(
                subscription = %subscription_id,
                event = occurrence.data.event_name().as_str(),
                event_id = %occurrence.event_id,
                attempts = made,
                reason,
                "MCP Events delivery failed"
            );
        }
    }

    pub(super) fn record_receipt(
        &self,
        event_id: String,
        webhook_id: String,
        event_type: String,
        attempts: u32,
        outcome: AttemptOutcome,
        latency_ms: u64,
    ) {
        self.receipts.record(WebhookDeliveryReceipt {
            event_id,
            webhook_id,
            event_type,
            status_code: outcome.status_code,
            attempts,
            latency_ms,
            timestamp_ms: protocol::now_ms(),
            error: outcome.error.map(str::to_owned),
        });
    }

    /// Sleep for the fixed retry delay after `attempt`, if one remains.
    async fn wait_before_retry(&self, attempt: usize) {
        if let Some(delay_ms) = self.timing.retry_delays_ms.get(attempt) {
            if *delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(*delay_ms)).await;
            }
        }
    }
}

fn destination_error_outcome(error: DestinationError) -> AttemptOutcome {
    match error {
        DestinationError::Invalid => AttemptOutcome::terminal_transport(),
    }
}

fn bearer_header(token: &[u8]) -> Option<reqwest::header::HeaderValue> {
    let mut value = Vec::with_capacity(7 + token.len());
    value.extend_from_slice(b"Bearer ");
    value.extend_from_slice(token);
    let mut header = reqwest::header::HeaderValue::from_bytes(&value).ok()?;
    header.set_sensitive(true);
    Some(header)
}

fn classify_callback_error(error: CallbackError) -> AttemptOutcome {
    match error {
        CallbackError::Timeout => AttemptOutcome::timeout(),
        CallbackError::Dns | CallbackError::Transport => AttemptOutcome::transport(),
        CallbackError::Redirect => AttemptOutcome {
            status_code: None,
            error: Some("redirect refused"),
            retryable: false,
        },
        CallbackError::BlockedAddress
        | CallbackError::ChallengeFailed
        | CallbackError::InvalidUrl(_)
        | CallbackError::HttpStatus(_) => AttemptOutcome::terminal_transport(),
    }
}

#[cfg(test)]
mod tests {
    use super::bearer_header;

    #[test]
    fn bearer_header_is_marked_sensitive() {
        let header = bearer_header(b"cursor-token").expect("valid bearer header");
        assert_eq!(header, "Bearer cursor-token");
        assert!(header.is_sensitive());
    }
}
