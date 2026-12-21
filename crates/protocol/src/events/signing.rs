//! Standard Webhooks signing keys, signatures, and verification challenges.

use std::fmt;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::{hex_lower, random_mcp_id};

use super::{
    MAX_EVENT_SUBSCRIPTION_TTL_MS, MAX_WEBHOOK_SECRET_BYTES, MIN_EVENT_SUBSCRIPTION_TTL_MS,
    MIN_WEBHOOK_SECRET_BYTES, WEBHOOK_SECRET_PREFIX,
};

/// Clamp a requested subscription TTL to the documented 60-second to 7-day window.
pub fn clamp_event_subscription_ttl_ms(requested_ms: i64) -> i64 {
    requested_ms.clamp(MIN_EVENT_SUBSCRIPTION_TTL_MS, MAX_EVENT_SUBSCRIPTION_TTL_MS)
}

/// Decoded Standard Webhooks signing key. `Debug` never prints key bytes.
#[derive(Clone)]
pub struct WebhookSigningKey(Vec<u8>);

impl fmt::Debug for WebhookSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

impl WebhookSigningKey {
    /// Validate already-decoded key bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        if !(MIN_WEBHOOK_SECRET_BYTES..=MAX_WEBHOOK_SECRET_BYTES).contains(&bytes.len()) {
            return Err(format!(
                "the signing key must decode to {MIN_WEBHOOK_SECRET_BYTES}..={MAX_WEBHOOK_SECRET_BYTES} bytes"
            ));
        }
        Ok(Self(bytes))
    }

    /// Parse one `whsec_<Base64>` subscription signing secret.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let encoded = raw
            .strip_prefix(WEBHOOK_SECRET_PREFIX)
            .ok_or_else(|| "the signing secret must start with whsec_".to_owned())?;
        if encoded.is_empty() {
            return Err("the signing secret has no Base64 key".to_owned());
        }
        let bytes = STANDARD
            .decode(encoded)
            .or_else(|_| STANDARD_NO_PAD.decode(encoded))
            .map_err(|_| "the signing secret is not valid Base64".to_owned())?;
        Self::from_bytes(bytes)
    }

    /// Raw decoded key bytes, used only for at-rest encryption and comparisons.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// Constant-time equality over the decoded key bytes.
    pub fn matches(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && bool::from(self.0.as_slice().ct_eq(other.0.as_slice()))
    }

    /// Standard Webhooks `webhook-signature` value over exact body bytes.
    pub fn signature_header(&self, webhook_id: &str, timestamp_secs: i64, body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0)
            .expect("HMAC-SHA256 accepts a key of any length");
        mac.update(webhook_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp_secs.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes()))
    }
}

/// One-time message id for the subscriber verification challenge.
pub fn verification_webhook_id() -> String {
    random_mcp_id("msg_verification_")
}

/// One fresh, unguessable subscriber verification challenge value.
pub fn verification_challenge() -> String {
    hex_lower(rand::random::<[u8; 32]>())
}
