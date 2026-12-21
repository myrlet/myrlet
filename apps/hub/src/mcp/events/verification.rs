//! Single-use callback verification challenge and the bounded verification cache.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use protocol::{
    sha256_hex, verification_challenge, verification_webhook_id, EventPrincipalKind,
    WebhookSigningKey,
};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

use super::callback::{CallbackError, SignedCallbackHeaders};
use super::McpEvents;

/// Bounded verification cache lifetime and entry count.
pub(super) const VERIFICATION_CACHE_TTL: Duration = Duration::from_secs(300);
const VERIFICATION_CACHE_CAPACITY: usize = 256;

pub(super) struct VerificationCache {
    entries: Mutex<HashMap<String, Instant>>,
    ttl: Duration,
    pub(super) capacity: usize,
}

impl VerificationCache {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            ttl: VERIFICATION_CACHE_TTL,
            capacity: VERIFICATION_CACHE_CAPACITY,
        }
    }

    pub(super) fn is_verified(&self, key: &str, now: Instant) -> bool {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.retain(|_, verified_at| now.saturating_duration_since(*verified_at) < self.ttl);
        entries.contains_key(key)
    }

    pub(super) fn remember(&self, key: String, now: Instant) {
        let capacity = self.capacity.max(1);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.retain(|_, verified_at| now.saturating_duration_since(*verified_at) < self.ttl);
        if entries.len() >= capacity && !entries.contains_key(&key) {
            if let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, verified_at)| **verified_at)
                .map(|(key, _)| key.clone())
            {
                entries.remove(&oldest);
            }
        }
        entries.insert(key, now);
    }
}

/// Bounded verification cache identity: authenticated principal, callback URL, and
/// signing key material. A refreshed or rotated secret therefore never reuses a prior
/// verification, while a repeated subscription to the same verified callback and key does
/// not trigger another challenge.
pub(super) fn verification_cache_key(
    principal_kind: EventPrincipalKind,
    principal_id: &str,
    callback_url: &str,
    signing_key: &WebhookSigningKey,
) -> String {
    let secret_digest = sha256_hex(signing_key.bytes());
    format!(
        "{}\0{}\0{}\0{}",
        principal_kind.as_str(),
        principal_id,
        callback_url,
        secret_digest
    )
}

pub(super) fn signing_timestamp_secs() -> i64 {
    protocol::now_ms().max(0) / 1_000
}

pub(super) async fn verify_callback(
    events: &McpEvents,
    callback_url: &str,
    subscription_id: &str,
    signing_key: &WebhookSigningKey,
) -> Result<(), CallbackError> {
    let challenge = verification_challenge();
    let body = serde_json::to_vec(&json!({
        "type": "verification",
        "challenge": &challenge,
    }))
    .map_err(|_| CallbackError::Transport)?;
    let webhook_id = verification_webhook_id();
    let timestamp_secs = signing_timestamp_secs();
    let headers = SignedCallbackHeaders {
        webhook_id: webhook_id.clone(),
        webhook_timestamp: timestamp_secs.to_string(),
        webhook_signature: signing_key.signature_header(&webhook_id, timestamp_secs, &body),
        subscription_id: subscription_id.to_owned(),
    };
    let response = events
        .callback
        .post(
            callback_url,
            &headers,
            &body,
            true,
            events.timing.attempt_timeout,
        )
        .await?;
    if (300..400).contains(&response.status) {
        return Err(CallbackError::Redirect);
    }
    if !(200..300).contains(&response.status) {
        return Err(CallbackError::HttpStatus(response.status));
    }
    let echoed = serde_json::from_slice::<Value>(&response.body)
        .ok()
        .and_then(|value| {
            value
                .get("challenge")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .ok_or(CallbackError::ChallengeFailed)?;
    let matches = echoed.len() == challenge.len()
        && bool::from(echoed.as_bytes().ct_eq(challenge.as_bytes()));
    if !matches {
        return Err(CallbackError::ChallengeFailed);
    }
    Ok(())
}
