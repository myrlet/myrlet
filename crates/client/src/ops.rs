//! Hub Task control-plane operations over the native [`Client`].

mod artifacts;
mod schedules;
mod tasks;
mod urls;

use urls::normalize_base_url;
pub use urls::{normalize_http_url, validate_http_url};

use std::fmt;

use protocol::{GlobalSnapshot, HealthResponse, SpaceId, StatsResponse, UsageStatsResponse};
use serde::de::DeserializeOwned;

use crate::error::ClientError;
use crate::stream::EventStream;
use crate::transport::{self, PublicProbe};
use crate::wire::encode_json;

/// Authenticated Hub client. `Debug` never reveals the bearer credential.
#[derive(Clone)]
pub struct Client {
    pub(crate) base_url: String,
    pub(crate) bearer: String,
    pub(crate) http: reqwest::Client,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &"<redacted>")
            .field("bearer", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Build a native client with a fresh verifying `reqwest` transport.
    pub fn new(
        base_url: impl Into<String>,
        bearer: impl Into<String>,
    ) -> Result<Self, ClientError> {
        Self::new_with_ca(base_url, bearer, None)
    }

    /// Build a verifying client with an optional additional PEM CA bundle.
    pub fn new_with_ca(
        base_url: impl Into<String>,
        bearer: impl Into<String>,
        ca_file: Option<&std::path::Path>,
    ) -> Result<Self, ClientError> {
        Ok(Self {
            base_url: normalize_base_url(&base_url.into())?,
            bearer: bearer.into(),
            http: transport::client(ca_file)?,
        })
    }

    /// Unauthenticated liveness probe (`GET /v1/health`).
    pub async fn health(&self) -> Result<HealthResponse, ClientError> {
        decode_direct(
            &self
                .exchange(reqwest::Method::GET, "/v1/health", false, None, None)
                .await?,
        )
    }

    /// Unauthenticated liveness probe with round-trip latency and the Hub's `Date`
    /// header (`GET /v1/health`).
    pub async fn health_probe(&self) -> Result<HealthProbe, ClientError> {
        let url = format!("{}/v1/health", self.base_url);
        let probe =
            transport::probe(&self.http, &url, |status| (200..300).contains(&status)).await?;
        let health: HealthResponse = decode_direct(&probe.body)?;
        Ok(HealthProbe {
            status: health.status,
            latency_ms: probe.latency_ms,
            server_time_ms: probe.server_time_ms,
        })
    }

    /// Unauthenticated GET probe for one path appended to the validated base URL.
    ///
    /// `timeout` bounds the whole request and any successful response body, which is
    /// capped at 64 KiB. No bearer credential is attached.
    pub async fn public_probe(
        &self,
        path: &str,
        timeout: std::time::Duration,
    ) -> Result<PublicProbe, ClientError> {
        if !path.starts_with('/') {
            return Err(ClientError::InvalidArgument(
                "public probe path must start with '/'".to_string(),
            ));
        }
        let url = format!("{}{path}", self.base_url);
        transport::public_probe(&self.http, &url, timeout).await
    }

    /// Consistent cluster read (`GET /v1/snapshot`).
    pub async fn snapshot(&self) -> Result<GlobalSnapshot, ClientError> {
        self.get_json("/v1/snapshot").await
    }

    /// Read the Hub operations overview (`GET /v1/stats`).
    pub async fn stats(&self) -> Result<StatsResponse, ClientError> {
        self.get_json("/v1/stats").await
    }

    /// Read usage and latency analytics (`GET /v1/stats/usage`).
    ///
    /// `space_id` restricts the Task cohort to one Space; `since` is the raw duration
    /// (for example `24h`) or RFC3339 timestamp the Hub resolves against its own clock.
    pub async fn stats_usage(
        &self,
        space_id: Option<&SpaceId>,
        since: Option<&str>,
    ) -> Result<UsageStatsResponse, ClientError> {
        let path = query_path("/v1/stats/usage".to_owned(), |query| {
            if let Some(space_id) = space_id {
                query.append_pair("spaceId", space_id.as_str());
            }
            if let Some(since) = since {
                query.append_pair("since", since);
            }
        });
        self.get_json(&path).await
    }

    /// Authenticated `GET` returning the raw body on a 2xx status.
    pub(crate) async fn get(&self, path: &str) -> Result<bytes::Bytes, ClientError> {
        self.exchange(reqwest::Method::GET, path, true, None, None)
            .await
    }

    /// Authenticated `GET` decoded directly into one canonical DTO.
    pub(crate) async fn get_json<R: DeserializeOwned>(&self, path: &str) -> Result<R, ClientError> {
        decode_direct(&self.get(path).await?)
    }

    /// Authenticated bodyless POST decoded directly into one canonical DTO.
    pub(crate) async fn post_json<R: DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<R, ClientError> {
        decode_direct(
            &self
                .exchange(reqwest::Method::POST, path, true, None, None)
                .await?,
        )
    }

    /// Authenticated bodyless POST whose response body is ignored.
    pub(crate) async fn post_empty(&self, path: &str) -> Result<(), ClientError> {
        self.exchange(reqwest::Method::POST, path, true, None, None)
            .await
            .map(|_| ())
    }

    /// Authenticated POST, PUT or PATCH with a JSON body and a typed JSON response.
    pub(crate) async fn write_json<R: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        idempotency_key: Option<&str>,
        request: &impl serde::Serialize,
    ) -> Result<R, ClientError> {
        let body = self
            .exchange(
                method,
                path,
                true,
                idempotency_key,
                Some(encode_json(request)?),
            )
            .await?;
        decode_direct(&body)
    }

    /// Authenticated, bodyless DELETE that returns a JSON receipt.
    pub(crate) async fn delete_json<R: DeserializeOwned>(
        &self,
        path: &str,
        idempotency_key: Option<&str>,
    ) -> Result<R, ClientError> {
        let body = self
            .exchange(reqwest::Method::DELETE, path, true, idempotency_key, None)
            .await?;
        decode_direct(&body)
    }

    /// Open a live subscription, optionally resuming after a previously observed
    /// `event_seq` within the same `epoch`.
    pub async fn open_events(
        &self,
        after_event: Option<u64>,
        epoch: Option<&str>,
    ) -> Result<EventStream, ClientError> {
        let path = query_path("/v1/events".to_owned(), |query| {
            if let Some(after_event) = after_event {
                query.append_pair("after_event", &after_event.to_string());
                if let Some(epoch) = epoch {
                    query.append_pair("epoch", epoch);
                }
            }
        });
        let url = format!("{}{path}", self.base_url);
        transport::open_sse(&self.http, &url, &self.bearer).await
    }

    /// Send one request and map non-2xx responses onto typed [`ClientError`]s.
    pub(crate) async fn exchange(
        &self,
        method: reqwest::Method,
        path: &str,
        authenticated: bool,
        idempotency_key: Option<&str>,
        body: Option<Vec<u8>>,
    ) -> Result<bytes::Bytes, ClientError> {
        let url = format!("{}{path}", self.base_url);
        let bearer = authenticated.then_some(self.bearer.as_str());
        transport::send(&self.http, method, &url, bearer, idempotency_key, body).await
    }
}

/// One unauthenticated Hub liveness observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthProbe {
    /// Hub-reported liveness status (`"ok"`).
    pub status: String,
    /// End-to-end round-trip time for the probe, in milliseconds.
    pub latency_ms: u64,
    /// The Hub response `Date` header parsed to Unix milliseconds, when present.
    pub server_time_ms: Option<i64>,
}

/// Single-pass JSON decode into a canonical DTO (never routes through `serde_json::Value`).
pub(crate) fn decode_direct<R: DeserializeOwned>(body: &[u8]) -> Result<R, ClientError> {
    // The serde message can contain arbitrary response values (including credentials).
    serde_json::from_slice(body).map_err(|error| {
        ClientError::Decode(format!(
            "invalid JSON response ({:?} at line {}, column {})",
            error.classify(),
            error.line(),
            error.column()
        ))
    })
}

/// Reject an ID or capability name that is not one validated URL path segment.
///
/// Every ID and capability route interpolates its argument into the URL path, so each
/// value is checked against the canonical rule for its kind before that happens.
/// A rejected value is never echoed back.
pub(crate) fn invalid_id() -> ClientError {
    ClientError::InvalidArgument("the value is not a canonical identifier for its kind".to_string())
}

/// Append a percent-encoded query string built from present fields.
pub(crate) fn query_path(
    mut path: String,
    append: impl FnOnce(&mut url::form_urlencoded::Serializer<'static, String>),
) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    append(&mut query);
    let query = query.finish();
    if !query.is_empty() {
        path.push('?');
        path.push_str(&query);
    }
    path
}

/// Inbox and Space Chat use different names for the opaque message cursor.
pub(crate) fn message_page_path(
    path: String,
    limit: Option<u8>,
    cursor_name: &str,
    cursor: Option<&str>,
) -> String {
    query_path(path, |query| {
        if let Some(limit) = limit {
            query.append_pair("limit", &limit.to_string());
        }
        if let Some(cursor) = cursor {
            query.append_pair(cursor_name, cursor);
        }
    })
}

#[cfg(test)]
mod tests;
