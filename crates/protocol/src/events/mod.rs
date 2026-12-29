//! Remote MCP Events protocol: catalog metadata, subscription filters, internal occurrences,
//! and the OpenAI webhook body adapter (`docs/architecture/mcp-events.md`).
//!
//! The internal occurrence is a typed domain value produced inside authoritative Store
//! transactions. The external body and signing headers are a separate wire adapter so the
//! Hub's occurrence model never depends on the webhook serialization.

mod catalog;
mod occurrence;
mod signing;
mod wire;

/// Maximum encoded webhook body size accepted for one delivery.
pub const MAX_EVENT_WEBHOOK_BODY_BYTES: usize = 256 * 1024;
/// Maximum callback URL length in UTF-8 bytes.
pub const MAX_EVENT_CALLBACK_URL_BYTES: usize = 2048;
/// Default subscription lifetime when `ttlMs` is omitted.
pub const DEFAULT_EVENT_SUBSCRIPTION_TTL_MS: i64 = 24 * 60 * 60 * 1_000;
/// Shortest subscription lifetime a caller may request.
pub const MIN_EVENT_SUBSCRIPTION_TTL_MS: i64 = 60 * 1_000;
/// Longest subscription lifetime a caller may request.
pub const MAX_EVENT_SUBSCRIPTION_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
/// Maximum active dynamic MCP Events subscriptions across the Hub.
pub const MAX_EVENT_SUBSCRIPTIONS: usize = 256;
/// Maximum active dynamic MCP Events subscriptions owned by one principal.
pub const MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL: usize = 32;

/// JSON-RPC error: event, subscription, or filter target not found.
pub const EVENT_ERROR_NOT_FOUND: i64 = -32011;
/// JSON-RPC error: the authenticated principal may not use Events.
pub const EVENT_ERROR_FORBIDDEN: i64 = -32012;
/// JSON-RPC error: the active subscription quota is exhausted.
pub const EVENT_ERROR_RESOURCE_EXHAUSTED: i64 = -32013;
/// JSON-RPC error: unsupported feature such as replay, cursor, or a deferred event.
pub const EVENT_ERROR_UNSUPPORTED: i64 = -32014;
/// JSON-RPC error: callback verification or delivery endpoint failure.
pub const EVENT_ERROR_CALLBACK: i64 = -32015;

/// Standard Webhooks signing-secret prefix.
pub const WEBHOOK_SECRET_PREFIX: &str = "whsec_";
/// Minimum decoded Standard Webhooks signing-key bytes.
pub const MIN_WEBHOOK_SECRET_BYTES: usize = 24;
/// Maximum decoded Standard Webhooks signing-key bytes.
pub const MAX_WEBHOOK_SECRET_BYTES: usize = 64;

/// Header carrying the event id (or verification message id).
pub const WEBHOOK_ID_HEADER: &str = "webhook-id";
/// Header carrying the Unix-seconds signing timestamp.
pub const WEBHOOK_TIMESTAMP_HEADER: &str = "webhook-timestamp";
/// Header carrying the Standard Webhooks `v1,<base64>` signature.
pub const WEBHOOK_SIGNATURE_HEADER: &str = "webhook-signature";
/// Header identifying the MCP Events subscription.
pub const MCP_SUBSCRIPTION_ID_HEADER: &str = "X-MCP-Subscription-Id";

pub use catalog::*;
pub use occurrence::*;
pub use signing::*;
pub use wire::*;

#[cfg(test)]
mod tests;
