//! Durable dynamic outbound webhooks (`webhooks.md`): metadata in SQLite and
//! secret/bearer/header material sealed with the Hub-local AES-256-GCM master key.
//! Delivery stays in memory.

mod records;
mod rules;
mod sealed;
mod types;
mod write;

pub(crate) use records::{
    get_webhook, get_webhook_with_secrets, list_webhook_candidates, list_webhooks,
    list_webhooks_with_secrets,
};
pub use types::{
    HeadersUpdate, NewWebhook, SecretUpdate, StoredWebhook, StoredWebhookCandidate,
    StoredWebhookWithSecrets, WebhookFilterUpdate, WebhookUpdate,
};
pub(crate) use write::{create_webhook, delete_webhook, update_webhook};
