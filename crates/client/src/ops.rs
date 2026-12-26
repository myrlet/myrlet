//! Hub Task control-plane operations over the native [`Client`].

use std::fmt;

use protocol::{
    ActivityPage, CancelTaskRequest, GlobalSnapshot, HealthResponse, PendingTaskUpdate,
    RoundDetail, RoundPage, SpaceId, StatsResponse, TakeOwnershipRequest, TaskArchiveFilter,
    TaskBundleImportRequest, TaskBundleImportResponse, TaskDefinition, TaskEligibility, TaskId,
    TaskListQuery, TaskListResponse, TaskReadResponse, TaskReceipt, TaskTreeDirection,
    TaskTreeResponse, TriggerTaskRequest, TriggerTaskResponse, UsageStatsResponse,
};
use serde::de::DeserializeOwned;
use tokio::io::AsyncWriteExt;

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
            .field("base_url", &self.base_url)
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
        let url = format!("{}{path}", self.base_url);
        transport::public_probe(&self.http, &url, timeout).await
    }

    /// Consistent cluster read (`GET /v1/snapshot`).
    pub async fn snapshot(&self) -> Result<GlobalSnapshot, ClientError> {
        decode_direct(&self.get("/v1/snapshot").await?)
    }

    /// Bounded Task summary page (`GET /v1/tasks`) with optional filters and cursor.
    ///
    /// Readable with either credential. The path is built from the query so a filter value
    /// is carried verbatim; server-side authorization still decides what it may return.
    pub async fn list_tasks(&self, query: &TaskListQuery) -> Result<TaskListResponse, ClientError> {
        let mut pairs = url::form_urlencoded::Serializer::new(String::new());
        if let Some(status) = query.status {
            pairs.append_pair("status", status.as_str());
        }
        if let Some(parent) = &query.parent_task_id {
            pairs.append_pair("parentTaskId", parent.as_str());
        }
        if let Some(space_id) = &query.space_id {
            pairs.append_pair("spaceId", space_id.as_str());
        }
        if let Some(worker) = &query.claimed_worker_id {
            pairs.append_pair("claimedWorkerId", worker.as_str());
        }
        if let Some(worker) = &query.owner_worker_id {
            pairs.append_pair("ownerWorkerId", worker.as_str());
        }
        if query.archived != TaskArchiveFilter::Include {
            pairs.append_pair("archived", query.archived.as_str());
        }
        if let Some(cursor) = &query.cursor {
            pairs.append_pair("cursor", cursor);
        }
        if let Some(limit) = query.limit {
            pairs.append_pair("limit", &limit.to_string());
        }
        let filters = pairs.finish();
        let path = if filters.is_empty() {
            "/v1/tasks".to_owned()
        } else {
            format!("/v1/tasks?{filters}")
        };
        decode_direct(&self.get(&path).await?)
    }

    /// Read the Hub operations overview (`GET /v1/stats`).
    pub async fn stats(&self) -> Result<StatsResponse, ClientError> {
        decode_direct(&self.get("/v1/stats").await?)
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
        let mut pairs = url::form_urlencoded::Serializer::new(String::new());
        if let Some(space_id) = space_id {
            pairs.append_pair("spaceId", space_id.as_str());
        }
        if let Some(since) = since {
            pairs.append_pair("since", since);
        }
        let query = pairs.finish();
        let path = if query.is_empty() {
            "/v1/stats/usage".to_owned()
        } else {
            format!("/v1/stats/usage?{query}")
        };
        decode_direct(&self.get(&path).await?)
    }

    /// Submit one Task, authorizing it for execution (`POST /v1/tasks`).
    pub async fn create_task(
        &self,
        idempotency_key: &str,
        def: &TaskDefinition,
    ) -> Result<TaskReceipt, ClientError> {
        let body = self
            .post(
                "/v1/tasks",
                Some(idempotency_key),
                encode_json(&def.submission_json()),
            )
            .await?;
        let response: protocol::SubmitTaskResponse = decode_direct(&body)?;
        Ok(response.task)
    }

    /// Create one Task as an editable `draft` without authorizing execution
    /// (`POST /v1/tasks/drafts`).
    pub async fn create_draft(
        &self,
        idempotency_key: &str,
        def: &TaskDefinition,
    ) -> Result<TaskReceipt, ClientError> {
        let body = self
            .post("/v1/tasks/drafts", Some(idempotency_key), encode_json(def))
            .await?;
        decode_direct(&body)
    }

    /// Manually release an existing draft Task (`POST /v1/tasks/{id}/trigger`).
    ///
    /// The Task ID never changes; a repeat draft's response carries `nextDraftId`.
    pub async fn trigger_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        request: &TriggerTaskRequest,
    ) -> Result<TriggerTaskResponse, ClientError> {
        let path = format!("/v1/tasks/{id}/trigger");
        let body = self
            .post(&path, Some(idempotency_key), encode_json(request))
            .await?;
        decode_direct(&body)
    }

    /// Submit an atomic Task bundle (`POST /v1/task-bundles/import`).
    pub async fn import_bundle(
        &self,
        idempotency_key: &str,
        req: &TaskBundleImportRequest,
    ) -> Result<TaskBundleImportResponse, ClientError> {
        let path = "/v1/task-bundles/import";
        let body = self
            .post(path, Some(idempotency_key), encode_json(req))
            .await?;
        decode_direct(&body)
    }

    /// Read one Task within the credential's visibility (`GET /v1/tasks/{id}`).
    ///
    /// A global reader receives the full record and an empty `related` list; a `worker`-tier
    /// Worker receives the full record plus one-hop related summaries in readable Spaces.
    pub async fn get_task(&self, id: &TaskId) -> Result<TaskReadResponse, ClientError> {
        decode_direct(&self.get(&format!("/v1/tasks/{id}")).await?)
    }

    /// Stream one confirmed Artifact's exact bytes
    /// (`GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}`).
    ///
    /// The caller reads the confirmed metadata and full-Task visibility before calling;
    /// the Hub still enforces the same read authorization. The response is written as it
    /// arrives, so a caller can verify and publish a complete file without buffering the
    /// whole Artifact in memory.
    pub async fn download_artifact<W>(
        &self,
        id: &TaskId,
        artifact_id: &str,
        writer: &mut W,
    ) -> Result<u64, ClientError>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        self.download_artifact_with_timeout(id, artifact_id, writer, transport::REQUEST_TIMEOUT)
            .await
    }

    async fn download_artifact_with_timeout<W>(
        &self,
        id: &TaskId,
        artifact_id: &str,
        writer: &mut W,
        timeout: std::time::Duration,
    ) -> Result<u64, ClientError>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        if !protocol::is_deliverable_id(artifact_id) {
            return Err(invalid_id());
        }
        let url = format!(
            "{}/v1/tasks/{id}/deliverable/artifacts/{artifact_id}",
            self.base_url
        );
        let request = self.http.get(&url).bearer_auth(&self.bearer);
        let mut response = http_transport::send_with_header_timeout(request, timeout)
            .await
            .map_err(transport::map_error)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(transport::http_error(response).await);
        }
        let mut written = 0u64;
        while let Some(chunk) = http_transport::next_chunk(&mut response, timeout)
            .await
            .map_err(transport::map_error)?
        {
            if written + chunk.len() as u64 > protocol::MAX_ARTIFACT_BYTES {
                return Err(ClientError::Decode(
                    "Artifact download exceeds the maximum Artifact size".to_string(),
                ));
            }
            writer
                .write_all(&chunk)
                .await
                .map_err(|error| ClientError::Write(error.to_string()))?;
            written += chunk.len() as u64;
        }
        writer
            .flush()
            .await
            .map_err(|error| ClientError::Write(error.to_string()))?;
        Ok(written)
    }

    /// Read bounded ancestors or descendants (`GET /v1/tasks/{id}/tree`).
    pub async fn get_task_tree(
        &self,
        id: &TaskId,
        direction: TaskTreeDirection,
        max_depth: Option<u8>,
        limit: Option<usize>,
    ) -> Result<TaskTreeResponse, ClientError> {
        let direction = direction.as_str();
        let mut path = format!("/v1/tasks/{id}/tree?direction={direction}");
        if let Some(depth) = max_depth {
            path.push_str(&format!("&maxDepth={depth}"));
        }
        if let Some(limit) = limit {
            path.push_str(&format!("&limit={limit}"));
        }
        decode_direct(&self.get(&path).await?)
    }

    /// Read one Task's claimability diagnostics (`GET /v1/tasks/{id}/eligibility`).
    pub async fn get_task_eligibility(&self, id: &TaskId) -> Result<TaskEligibility, ClientError> {
        decode_direct(&self.get(&format!("/v1/tasks/{id}/eligibility")).await?)
    }

    /// Apply edits to an unclaimed Task (`PATCH /v1/tasks/{id}`); no version fence.
    pub async fn update_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &PendingTaskUpdate,
    ) -> Result<TaskReceipt, ClientError> {
        let path = format!("/v1/tasks/{id}");
        self.write_json(reqwest::Method::PATCH, &path, Some(idempotency_key), req)
            .await
    }

    /// Cancel any non-terminal Task (`POST /v1/tasks/{id}/cancel`).
    pub async fn cancel_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &CancelTaskRequest,
    ) -> Result<TaskReceipt, ClientError> {
        let path = format!("/v1/tasks/{id}/cancel");
        let body = self
            .post(&path, Some(idempotency_key), encode_json(req))
            .await?;
        decode_direct(&body)
    }

    /// Take ownership of a Task (`POST /v1/tasks/{id}/owner`); emits `task.owner_changed`.
    pub async fn take_ownership(
        &self,
        idempotency_key: &str,
        id: &TaskId,
    ) -> Result<TaskReceipt, ClientError> {
        let path = format!("/v1/tasks/{id}/owner");
        let body = self
            .post(
                &path,
                Some(idempotency_key),
                encode_json(&TakeOwnershipRequest {}),
            )
            .await?;
        decode_direct(&body)
    }

    /// Read one page of a Task's Activity timeline (`GET /v1/tasks/{id}/activity`).
    ///
    /// Activity is Task-scoped and is not filtered by Round. `after` is exclusive `seq`,
    /// and `limit` is bounded by the Hub.
    pub async fn get_task_activity(
        &self,
        id: &TaskId,
        after: Option<u64>,
        limit: Option<usize>,
    ) -> Result<ActivityPage, ClientError> {
        let mut path = format!("/v1/tasks/{id}/activity");
        let mut separator = '?';
        if let Some(after) = after {
            path.push_str(&format!("{separator}after={after}"));
            separator = '&';
        }
        if let Some(limit) = limit {
            path.push_str(&format!("{separator}limit={limit}"));
        }
        decode_direct(&self.get(&path).await?)
    }

    /// Read one ascending page of Round summaries (`GET /v1/tasks/{id}/rounds`).
    ///
    /// `after` resumes after the last returned Round number; `limit` defaults to the protocol
    /// default and the Hub clamps it to the maximum page bound.
    pub async fn rounds(
        &self,
        id: &TaskId,
        after: Option<u32>,
        limit: Option<u32>,
    ) -> Result<RoundPage, ClientError> {
        let mut path = format!("/v1/tasks/{id}/rounds");
        let mut separator = '?';
        if let Some(after) = after {
            path.push_str(&format!("{separator}after={after}"));
            separator = '&';
        }
        if let Some(limit) = limit {
            path.push_str(&format!("{separator}limit={limit}"));
        }
        decode_direct(&self.get(&path).await?)
    }

    /// Read one Round with its latest Progress and optional Result
    /// (`GET /v1/tasks/{id}/rounds/{number}`).
    pub async fn round(&self, id: &TaskId, number: u32) -> Result<RoundDetail, ClientError> {
        decode_direct(&self.get(&format!("/v1/tasks/{id}/rounds/{number}")).await?)
    }

    /// Authenticated `GET` returning the raw body on a 2xx status.
    pub(crate) async fn get(&self, path: &str) -> Result<bytes::Bytes, ClientError> {
        self.exchange(reqwest::Method::GET, path, true, None, None)
            .await
    }

    /// Authenticated `POST` with an explicit optional idempotency key and request body.
    pub(crate) async fn post(
        &self,
        path: &str,
        idempotency_key: Option<&str>,
        body: Vec<u8>,
    ) -> Result<bytes::Bytes, ClientError> {
        self.exchange(
            reqwest::Method::POST,
            path,
            true,
            idempotency_key,
            Some(body),
        )
        .await
    }

    /// Authenticated PUT or PATCH with a JSON body and a typed JSON response.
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
                Some(encode_json(request)),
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
        let mut url = format!("{}/v1/events", self.base_url);
        if let Some(after_event) = after_event {
            url.push_str(&format!("?after_event={after_event}"));
            if let Some(epoch) = epoch {
                url.push_str(&format!("&epoch={}", encode_query_value(epoch)));
            }
        }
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
    serde_json::from_slice(body).map_err(|error| ClientError::Decode(error.to_string()))
}

/// Reject an ID or capability name that is not one validated URL path segment.
///
/// Every ID and capability route interpolates its argument into the URL path, so each
/// value is checked against the canonical rule for its kind before that happens.
/// A rejected value is never echoed back.
pub(crate) fn invalid_id() -> ClientError {
    ClientError::InvalidArgument("the value is not a canonical identifier for its kind".to_string())
}

/// Inbox and Space Chat use different names for the opaque message cursor.
pub(crate) fn message_page_path(
    mut path: String,
    limit: Option<u8>,
    cursor_name: &str,
    cursor: Option<&str>,
) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if let Some(limit) = limit {
        query.append_pair("limit", &limit.to_string());
    }
    if let Some(cursor) = cursor {
        query.append_pair(cursor_name, cursor);
    }
    let query = query.finish();
    if !query.is_empty() {
        path.push('?');
        path.push_str(&query);
    }
    path
}

/// Percent-encode one query value for interpolation into a Hub URL.
fn encode_query_value(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// Require an absolute `http(s)` URL with no credentials, query, or fragment; trim a trailing `/`.
pub fn normalize_http_url(raw: &str) -> Result<String, ClientError> {
    normalize_http_url_with(raw, "expected an absolute HTTP(S) URL")
}

/// Validate an absolute `http(s)` URL with a host and no embedded credentials.
pub fn validate_http_url(raw: &str) -> Result<String, ClientError> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| ClientError::InvalidUrl("expected an absolute HTTP(S) URL".to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ClientError::InvalidUrl(
            "expected an absolute HTTP(S) URL".to_string(),
        ));
    }
    Ok(parsed.to_string())
}

/// Require an absolute `http(s)` Hub URL with no query or fragment; trailing `/` is trimmed.
fn normalize_base_url(raw: &str) -> Result<String, ClientError> {
    normalize_http_url_with(raw, "expected an HTTP(S) Hub URL")
}

fn normalize_http_url_with(raw: &str, message: &str) -> Result<String, ClientError> {
    let parsed = url::Url::parse(raw).map_err(|_| ClientError::InvalidUrl(message.to_string()))?;
    let absolute = matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some();
    if !absolute
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(ClientError::InvalidUrl(message.to_string()));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

impl Client {
    /// List standalone Schedules (`GET /v1/schedules`).
    pub async fn list_schedules(&self) -> Result<protocol::ScheduleListResponse, ClientError> {
        decode_direct(&self.get("/v1/schedules").await?)
    }

    /// Read one Schedule (`GET /v1/schedules/{id}`).
    pub async fn get_schedule(
        &self,
        id: &protocol::ScheduleId,
    ) -> Result<protocol::Schedule, ClientError> {
        decode_direct(&self.get(&format!("/v1/schedules/{id}")).await?)
    }

    /// Create one Schedule (`POST /v1/schedules`).
    pub async fn create_schedule(
        &self,
        idempotency_key: &str,
        request: &protocol::CreateScheduleRequest,
    ) -> Result<protocol::Schedule, ClientError> {
        decode_direct(
            &self
                .post("/v1/schedules", Some(idempotency_key), encode_json(request))
                .await?,
        )
    }

    /// Edit one Schedule (`PATCH /v1/schedules/{id}`).
    pub async fn update_schedule(
        &self,
        idempotency_key: &str,
        id: &protocol::ScheduleId,
        request: &protocol::UpdateScheduleRequest,
    ) -> Result<protocol::Schedule, ClientError> {
        self.write_json(
            reqwest::Method::PATCH,
            &format!("/v1/schedules/{id}"),
            Some(idempotency_key),
            request,
        )
        .await
    }

    /// Delete one Schedule (`DELETE /v1/schedules/{id}`).
    pub async fn delete_schedule(
        &self,
        idempotency_key: &str,
        id: &protocol::ScheduleId,
    ) -> Result<protocol::DeleteScheduleResponse, ClientError> {
        self.delete_json(&format!("/v1/schedules/{id}"), Some(idempotency_key))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::Client;
    use crate::error::ClientError;
    use protocol::TaskId;
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn artifact_server(
        response: &'static [u8],
        stall: bool,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 512];
            let _ = stream.read(&mut request).await;
            let _ = stream.write_all(response).await;
            let _ = stream.flush().await;
            if stall {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
        (address, server)
    }

    #[tokio::test]
    async fn artifact_download_idle_timeout_bounds_a_stalled_body_and_redacts_the_url() {
        let (address, server) = artifact_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello",
            true,
        )
        .await;
        let client = Client::new(format!("http://{address}"), "token").unwrap();
        let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let started = Instant::now();
        let error = client
            .download_artifact_with_timeout(
                &task_id,
                "art_1",
                &mut tokio::io::sink(),
                Duration::from_millis(50),
            )
            .await
            .expect_err("the body stalls before Content-Length is satisfied");
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(!error.to_string().contains(&address.to_string()), "{error}");
        assert!(!error.to_string().contains(task_id.as_str()), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn artifact_download_transport_errors_never_echo_the_request_url() {
        let (address, server) = artifact_server(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhello",
            false,
        )
        .await;
        let client = Client::new(format!("http://{address}"), "token").unwrap();
        let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let error = client
            .download_artifact(&task_id, "art_1", &mut tokio::io::sink())
            .await
            .expect_err("the body ends before Content-Length");
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        let text = error.to_string();
        assert!(!text.contains("http://"), "{text}");
        assert!(!text.contains(&address.to_string()), "{text}");
        assert!(!text.contains(task_id.as_str()), "{text}");
        server.abort();
    }
}
