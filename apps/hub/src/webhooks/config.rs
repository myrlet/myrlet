//! Static `webhooks` entries from `hub/hub.yaml`: event names, URL safety, filters, signing
//! secrets, and bearer-token validation.
//!
//! One fact is owned here: which `webhooks` entries `hub.yaml` accepts and how an unsafe URL
//! or subscription is rejected at startup. Delivery behavior lives in the parent module.

use std::collections::HashSet;
use std::fmt;

use protocol::{EventFilter, EventName, SpaceId, TaskId, WebhookSigningKey, WorkerId};
use serde::Deserialize;
use url::{Host, Url};

pub use protocol::EventName as WebhookEvent;

/// Maximum `webhooks` entries in one `hub.yaml`.
pub const MAX_WEBHOOKS: usize = 64;
/// Maximum webhook `id` length in chars (`[a-z0-9][a-z0-9._-]*`).
pub const MAX_ID_CHARS: usize = protocol::MAX_WEBHOOK_ID_CHARS;
/// Maximum webhook `url` length in UTF-8 bytes.
pub const MAX_URL_BYTES: usize = 2048;
/// Maximum webhook `secret` length in UTF-8 bytes.
pub const MAX_SECRET_BYTES: usize = 256;
/// Maximum webhook `bearerToken` length in UTF-8 bytes.
pub const MAX_BEARER_TOKEN_BYTES: usize = 512;

/// One validated secret value (a signing secret or bearer token). Its `Debug` never prints the
/// value.
#[derive(Clone)]
pub struct Secret(Vec<u8>);

impl Secret {
    pub(crate) fn bytes(&self) -> &[u8] {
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
    pub bearer_token: Option<Secret>,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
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
    #[serde(default)]
    pub bearer_token: Option<String>,
    pub events: Vec<String>,
    #[serde(default)]
    pub space_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub worker_id: Option<String>,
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
            let Some(event) = EventName::parse(name) else {
                return Err(format!("{label}.events contains an unsupported event"));
            };
            if events.contains(&event) {
                return Err(format!("{label}.events repeats an event"));
            }
            events.push(event);
        }
        let filter = parse_filter(&label, &item)?;
        let secret = match item.secret {
            None => None,
            Some(value) if value.is_empty() || value.len() > MAX_SECRET_BYTES => {
                return Err(format!(
                    "{label}.secret must be 1..={MAX_SECRET_BYTES} UTF-8 bytes"
                ));
            }
            Some(value) if value.starts_with(protocol::WEBHOOK_SECRET_PREFIX) => {
                let key = WebhookSigningKey::parse(&value)
                    .map_err(|reason| format!("{label}.secret {reason}"))?;
                Some(Secret(key.bytes().to_vec()))
            }
            Some(value) => Some(Secret(value.into_bytes())),
        };
        let bearer_token = match item.bearer_token {
            None => None,
            Some(value) => {
                if !valid_bearer_token(&value) {
                    return Err(format!(
                        "{label}.bearerToken must be 1..={MAX_BEARER_TOKEN_BYTES} UTF-8 bytes without control characters"
                    ));
                }
                Some(Secret(value.into_bytes()))
            }
        };
        webhooks.push(Webhook {
            id: item.id,
            url: item.url,
            secret,
            bearer_token,
            events,
            filter,
            enabled: item.enabled,
        });
    }
    Ok(webhooks)
}

fn parse_filter(label: &str, item: &RawWebhook) -> Result<EventFilter, String> {
    let space_id = match item.space_id.as_deref() {
        None => None,
        Some(raw) => {
            let parsed = SpaceId::new(raw);
            if !parsed.is_canonical() {
                return Err(format!("{label}.spaceId is not a canonical Space id"));
            }
            Some(parsed)
        }
    };
    let task_id = match item.task_id.as_deref() {
        None => None,
        Some(raw) => Some(
            TaskId::new(raw).map_err(|_| format!("{label}.taskId is not a canonical Task id"))?,
        ),
    };
    let worker_id = match item.worker_id.as_deref() {
        None => None,
        Some(raw) => Some(
            WorkerId::new(raw)
                .map_err(|_| format!("{label}.workerId is not a canonical Worker id"))?,
        ),
    };
    Ok(EventFilter {
        space_id,
        task_id,
        worker_id,
    })
}

fn valid_id(id: &str) -> bool {
    protocol::is_webhook_id(id)
}

fn valid_bearer_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_BEARER_TOKEN_BYTES
        && !value.chars().any(char::is_control)
        && reqwest::header::HeaderValue::from_str(value).is_ok()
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
