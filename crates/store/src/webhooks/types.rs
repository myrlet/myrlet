//! Public data model for durable dynamic webhooks: sanitized stored metadata,
//! opened delivery material, and validated create/update inputs.

use std::collections::BTreeMap;
use std::fmt;

use protocol::{EventFilter, EventName};

/// Sanitized stored webhook metadata without secret, bearer, or header value material.
#[derive(Debug, Clone)]
pub struct StoredWebhook {
    pub id: String,
    pub url: String,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
    pub enabled: bool,
    pub has_secret: bool,
    pub has_bearer_token: bool,
    pub has_headers: bool,
    pub header_names: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Minimal stored webhook metadata used to select matching rows before opening secrets.
#[derive(Debug, Clone)]
pub struct StoredWebhookCandidate {
    pub id: String,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
    pub enabled: bool,
}

/// Stored webhook plus opened material for Hub delivery or an explicit test.
#[derive(Clone)]
pub struct StoredWebhookWithSecrets {
    pub webhook: StoredWebhook,
    pub secret: Option<Vec<u8>>,
    pub bearer_token: Option<Vec<u8>>,
    pub headers: BTreeMap<String, Vec<u8>>,
}

impl fmt::Debug for StoredWebhookWithSecrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredWebhookWithSecrets")
            .field("webhook", &self.webhook)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Input for creating one validated dynamic webhook.
pub struct NewWebhook {
    pub id: String,
    pub url: String,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
    pub enabled: bool,
    pub secret: Option<Vec<u8>>,
    pub bearer_token: Option<Vec<u8>>,
    pub headers: BTreeMap<String, String>,
}

/// One optional secret update: leave unchanged, clear, or replace.
#[derive(Default)]
pub enum SecretUpdate {
    #[default]
    Keep,
    Clear,
    Set(Vec<u8>),
}

/// Custom static header map update: leave unchanged, clear, replace, or apply incremental
/// set/clear operations for the CLI's single-header flags.
#[derive(Default)]
pub enum HeadersUpdate {
    #[default]
    Keep,
    Clear,
    Replace(BTreeMap<String, String>),
    Patch {
        set: BTreeMap<String, String>,
        clear: Vec<String>,
    },
}

/// Partial update for one dynamic webhook's optional scope filter.
///
/// `None` keeps the current field, `Some(None)` clears it, and `Some(Some(raw))` validates
/// and replaces it. Applying the patch inside the update transaction keeps concurrent
/// partial filter PATCHes from overwriting each other.
#[derive(Default)]
pub struct WebhookFilterUpdate {
    pub space_id: Option<Option<String>>,
    pub task_id: Option<Option<String>>,
    pub worker_id: Option<Option<String>>,
}

impl WebhookFilterUpdate {
    pub fn is_empty(&self) -> bool {
        self.space_id.is_none() && self.task_id.is_none() && self.worker_id.is_none()
    }
}

/// Validated partial update for one dynamic webhook.
#[derive(Default)]
pub struct WebhookUpdate {
    pub url: Option<String>,
    pub events: Option<Vec<EventName>>,
    pub filter: WebhookFilterUpdate,
    pub enabled: Option<bool>,
    pub secret: SecretUpdate,
    pub bearer_token: SecretUpdate,
    pub headers: HeadersUpdate,
}

impl WebhookUpdate {
    pub fn is_empty(&self) -> bool {
        self.url.is_none()
            && self.events.is_none()
            && self.filter.is_empty()
            && self.enabled.is_none()
            && matches!(self.secret, SecretUpdate::Keep)
            && matches!(self.bearer_token, SecretUpdate::Keep)
            && matches!(self.headers, HeadersUpdate::Keep)
    }
}
