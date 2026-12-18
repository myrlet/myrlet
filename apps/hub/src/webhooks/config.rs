//! Static `webhooks` entries from `hub/hub.yaml`: event names, URL safety, and validation.
//!
//! One fact is owned here: which `webhooks` entries `hub.yaml` accepts and how an unsafe URL
//! or subscription is rejected at startup. Delivery behavior lives in the parent module.

use std::collections::HashSet;
use std::fmt;

use serde::Deserialize;
use url::{Host, Url};

/// Maximum `webhooks` entries in one `hub.yaml`.
pub const MAX_WEBHOOKS: usize = 64;
/// Maximum webhook `id` length in chars (`[a-z0-9][a-z0-9._-]*`).
pub const MAX_ID_CHARS: usize = 64;
/// Maximum webhook `url` length in UTF-8 bytes.
pub const MAX_URL_BYTES: usize = 2048;
/// Maximum webhook `secret` length in UTF-8 bytes.
pub const MAX_SECRET_BYTES: usize = 256;

/// One high-signal event a webhook may subscribe to. Activity-level chatter is never an
/// event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookEvent {
    TaskFailed,
    InboxDecisionCreated,
    InboxMessageCreated,
    ChatOwnerMentioned,
    WorkerOffline,
    WorkerPendingApproval,
}

impl WebhookEvent {
    /// Every subscribable event, in the documented order.
    pub const ALL: [Self; 6] = [
        Self::TaskFailed,
        Self::InboxDecisionCreated,
        Self::InboxMessageCreated,
        Self::ChatOwnerMentioned,
        Self::WorkerOffline,
        Self::WorkerPendingApproval,
    ];

    /// Canonical wire name used in `hub.yaml`, the `event` field, and `X-Myrlet-Event`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TaskFailed => "task.failed",
            Self::InboxDecisionCreated => "inbox.decision_created",
            Self::InboxMessageCreated => "inbox.message_created",
            Self::ChatOwnerMentioned => "chat.owner_mentioned",
            Self::WorkerOffline => "worker.offline",
            Self::WorkerPendingApproval => "worker.pending_approval",
        }
    }

    /// Parse one canonical name; anything else is not subscribable.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|event| event.as_str() == name)
    }
}

/// One validated webhook signing secret. Its `Debug` never prints the value.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

/// One validated `webhooks` entry. Only validated values reach the dispatcher.
#[derive(Clone, Debug)]
pub struct Webhook {
    pub id: String,
    pub url: String,
    pub secret: Option<Secret>,
    pub events: Vec<WebhookEvent>,
    pub enabled: bool,
}

/// One `webhooks` entry exactly as written in `hub.yaml`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RawWebhook {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub secret: Option<String>,
    pub events: Vec<String>,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

/// Validate every configured entry; a rejected entry fails Hub startup. Reasons never echo a
/// `secret` value.
pub fn validate(raw: Vec<RawWebhook>) -> Result<Vec<Webhook>, String> {
    if raw.len() > MAX_WEBHOOKS {
        return Err(format!("at most {MAX_WEBHOOKS} webhooks may be configured"));
    }
    let mut ids = HashSet::new();
    let mut webhooks = Vec::with_capacity(raw.len());
    for (index, item) in raw.into_iter().enumerate() {
        let label = format!("webhooks[{index}]");
        if !valid_id(&item.id) {
            return Err(format!(
                "{label}.id must match [a-z0-9][a-z0-9._-]* and be at most {MAX_ID_CHARS} chars"
            ));
        }
        if !ids.insert(item.id.clone()) {
            return Err(format!("{label}.id duplicates another webhook id"));
        }
        validate_url(&item.url).map_err(|reason| format!("{label}.url {reason}"))?;
        if item.events.is_empty() {
            return Err(format!(
                "{label}.events must subscribe to at least one event"
            ));
        }
        let mut events = Vec::with_capacity(item.events.len());
        for name in &item.events {
            let Some(event) = WebhookEvent::parse(name) else {
                return Err(format!("{label}.events contains an unsupported event"));
            };
            if events.contains(&event) {
                return Err(format!("{label}.events repeats an event"));
            }
            events.push(event);
        }
        let secret = match item.secret {
            None => None,
            Some(value) if value.is_empty() || value.len() > MAX_SECRET_BYTES => {
                return Err(format!(
                    "{label}.secret must be 1..={MAX_SECRET_BYTES} UTF-8 bytes"
                ));
            }
            Some(value) => Some(Secret(value)),
        };
        webhooks.push(Webhook {
            id: item.id,
            url: item.url,
            secret,
            events,
            enabled: item.enabled,
        });
    }
    Ok(webhooks)
}

fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    id.chars().count() <= MAX_ID_CHARS
        && chars.all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
}

/// Only `https://` targets and loopback `http://` targets are accepted; embedded credentials
/// are always rejected.
fn validate_url(raw: &str) -> Result<(), &'static str> {
    if raw.len() > MAX_URL_BYTES {
        return Err("is longer than the 2048-byte webhook URL bound");
    }
    let url = Url::parse(raw).map_err(|_| "is not an absolute URL")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not embed credentials");
    }
    let host = url.host().ok_or("must name a host")?;
    match url.scheme() {
        "https" => Ok(()),
        "http" if loopback(host) => Ok(()),
        _ => Err("must use https:// or loopback http://"),
    }
}

fn loopback(host: Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
    }
}
