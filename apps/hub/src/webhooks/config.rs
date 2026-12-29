//! Static `webhooks` entries from `hub/hub.yaml`: event names, URL safety, filters, signing
//! secrets, and bearer-token validation.
//!
//! One fact is owned here: which `webhooks` entries `hub.yaml` accepts and how an unsafe URL
//! or subscription is rejected at startup. Delivery behavior lives in the parent module.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use protocol::{EventFilter, EventName, SpaceId, TaskId, WebhookSigningKey, WorkerId};
use serde::Deserialize;
use url::{Host, Url};

pub use protocol::EventName as WebhookEvent;

/// Maximum `webhooks` entries in one `hub.yaml`.
pub const MAX_WEBHOOKS: usize = protocol::MAX_WEBHOOKS;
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

    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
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
    pub headers: BTreeMap<String, Secret>,
    pub events: Vec<EventName>,
    pub filter: EventFilter,
    pub enabled: bool,
}

/// One `webhooks` entry exactly as written in `hub.yaml`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RawWebhook {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub secret: Option<String>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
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

impl fmt::Debug for RawWebhook {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let headers = self
            .headers
            .keys()
            .map(|name| (name.as_str(), "<redacted>"))
            .collect::<BTreeMap<_, _>>();
        formatter
            .debug_struct("RawWebhook")
            .field("id", &self.id)
            .field("url", &self.url)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("headers", &headers)
            .field("events", &self.events)
            .field("space_id", &self.space_id)
            .field("task_id", &self.task_id)
            .field("worker_id", &self.worker_id)
            .field("enabled", &self.enabled)
            .finish()
    }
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
        let events =
            parse_events_for_webhook(&item.events).map_err(|reason| format!("{label}.{reason}"))?;
        let filter = parse_filter_parts(
            item.space_id.as_deref(),
            item.task_id.as_deref(),
            item.worker_id.as_deref(),
        )
        .map_err(|reason| format!("{label}.{reason}"))?;
        let secret = parse_secret_value(item.secret.as_deref())
            .map_err(|reason| format!("{label}.{reason}"))?;
        let bearer_token = parse_bearer_value(item.bearer_token.as_deref())
            .map_err(|reason| format!("{label}.{reason}"))?;
        let headers =
            parse_headers_map(&item.headers).map_err(|reason| format!("{label}.{reason}"))?;
        webhooks.push(Webhook {
            id: item.id,
            url: item.url,
            secret,
            bearer_token,
            headers,
            events,
            filter,
            enabled: item.enabled,
        });
    }
    Ok(webhooks)
}

/// Validate a dynamic webhook event list using the same rules as static entries.
pub(crate) fn parse_events_for_webhook(raw: &[String]) -> Result<Vec<EventName>, String> {
    if raw.is_empty() {
        return Err("events must subscribe to at least one event".to_owned());
    }
    let mut events = Vec::with_capacity(raw.len());
    for name in raw {
        let Some(event) = EventName::parse(name) else {
            return Err("events contains an unsupported event".to_owned());
        };
        if events.contains(&event) {
            return Err("events repeats an event".to_owned());
        }
        events.push(event);
    }
    Ok(events)
}

/// Validate the optional Space/Task/Worker filter ids from a dynamic webhook request.
pub(crate) fn parse_filter_parts(
    space_id: Option<&str>,
    task_id: Option<&str>,
    worker_id: Option<&str>,
) -> Result<EventFilter, String> {
    let space_id = match space_id {
        None => None,
        Some(raw) => {
            let parsed = SpaceId::new(raw);
            if !parsed.is_canonical() {
                return Err("spaceId is not a canonical Space id".to_owned());
            }
            Some(parsed)
        }
    };
    let task_id = match task_id {
        None => None,
        Some(raw) => {
            Some(TaskId::new(raw).map_err(|_| "taskId is not a canonical Task id".to_owned())?)
        }
    };
    let worker_id = match worker_id {
        None => None,
        Some(raw) => Some(
            WorkerId::new(raw).map_err(|_| "workerId is not a canonical Worker id".to_owned())?,
        ),
    };
    Ok(EventFilter {
        space_id,
        task_id,
        worker_id,
    })
}

/// Validate one optional dynamic webhook signing secret; values are never echoed.
pub(crate) fn parse_secret_value(raw: Option<&str>) -> Result<Option<Secret>, String> {
    match raw {
        None => Ok(None),
        Some(value) if value.is_empty() || value.len() > MAX_SECRET_BYTES => {
            Err(format!("secret must be 1..={MAX_SECRET_BYTES} UTF-8 bytes"))
        }
        Some(value) if value.starts_with(protocol::WEBHOOK_SECRET_PREFIX) => {
            let key =
                WebhookSigningKey::parse(value).map_err(|reason| format!("secret {reason}"))?;
            Ok(Some(Secret(key.bytes().to_vec())))
        }
        Some(value) => Ok(Some(Secret(value.as_bytes().to_vec()))),
    }
}

/// Validate one custom header map and wrap its values as redacted secrets.
pub(crate) fn parse_headers_map(
    raw: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Secret>, String> {
    protocol::validate_webhook_headers(raw)?;
    Ok(raw
        .iter()
        .map(|(name, value)| (name.clone(), Secret::from_bytes(value.as_bytes().to_vec())))
        .collect())
}

/// Validate one optional dynamic webhook bearer token; values are never echoed.
pub(crate) fn parse_bearer_value(raw: Option<&str>) -> Result<Option<Secret>, String> {
    match raw {
        None => Ok(None),
        Some(value) if !valid_bearer_token(value) => Err(format!(
            "bearerToken must be 1..={MAX_BEARER_TOKEN_BYTES} UTF-8 bytes without control characters"
        )),
        Some(value) => Ok(Some(Secret(value.as_bytes().to_vec()))),
    }
}

/// Validate one dynamic webhook URL using the static-entry rule.
pub(crate) fn validate_dynamic_url(raw: &str) -> Result<(), String> {
    validate_url(raw)
        .map(drop)
        .map_err(|reason| format!("url {reason}"))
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
pub(super) fn validate_url(raw: &str) -> Result<Url, &'static str> {
    if raw.len() > MAX_URL_BYTES {
        return Err("is longer than the 2048-byte webhook URL bound");
    }
    let url = Url::parse(raw).map_err(|_| "is not an absolute URL")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not embed credentials");
    }
    let host = url.host().ok_or("must name a host")?;
    match url.scheme() {
        "https" => Ok(url),
        "http" if loopback(host) => Ok(url),
        _ => Err("must use https:// or loopback http://"),
    }
}

pub(super) fn loopback(host: Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
    }
}
