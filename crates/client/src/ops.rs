//! Hub Task control-plane operations over the native [`Client`].

use std::fmt;

use myrlet_protocol::{
    ActivityPage, CancelTaskRequest, FinishTaskRequest, GlobalSnapshot, HealthResponse,
    PendingTaskUpdate, StatsResponse, TakeOwnershipRequest, TaskBundleImportRequest,
    TaskBundleImportResponse, TaskDefinition, TaskEligibility, TaskId, TaskListQuery,
    TaskListResponse, TaskReadResponse, TaskRecord, TaskTreeDirection, TaskTreeResponse,
    TriggerTaskRequest, TriggerTaskResponse, SNAPSHOT_SCHEMA_VERSION,
};
use serde::de::DeserializeOwned;
use tokio::io::AsyncWriteExt;

use crate::error::ClientError;
use crate::stream::EventStream;
use crate::transport;
use crate::wire::encode_json;

/// Authenticated Hub client. `Debug` never reveals the bearer credential.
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

    /// Build a client over an existing verifying transport, so a command that already
    /// probed the Hub reuses the same TLS configuration.
    pub fn from_transport(
        base_url: impl Into<String>,
        bearer: impl Into<String>,
        http: reqwest::Client,
    ) -> Result<Self, ClientError> {
        Ok(Self {
            base_url: normalize_base_url(&base_url.into())?,
            bearer: bearer.into(),
            http,
        })
    }

    /// Unauthenticated liveness probe (`GET /v1/health`).
    pub async fn health(&self) -> Result<HealthResponse, ClientError> {
        decode_direct(
            &self
                .exchange("GET", "/v1/health", false, None, None)
                .await?,
        )
    }

    /// Consistent cluster read (`GET /v1/snapshot`); fails closed on an unknown schema version.
    pub async fn snapshot(&self) -> Result<GlobalSnapshot, ClientError> {
        let snapshot: GlobalSnapshot = decode_direct(&self.get("/v1/snapshot").await?)?;
        if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
            return Err(ClientError::Decode(format!(
                "unsupported snapshot schema version {}",
                snapshot.schema_version
            )));
        }
        Ok(snapshot)
    }

    /// Bounded Task summary page (`GET /v1/tasks`) with optional filters and cursor.
    ///
    /// Readable with either credential. The path is built from the query so a filter value
    /// is carried verbatim; server-side authorization still decides what it may return.
    pub async fn list_tasks(&self, query: &TaskListQuery) -> Result<TaskListResponse, ClientError> {
        let mut url = url::Url::parse(&format!("{}/v1/tasks", self.base_url))
            .map_err(|_| ClientError::InvalidUrl(self.base_url.clone()))?;
        {
            let mut pairs = url.query_pairs_mut();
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
            if let Some(cursor) = &query.cursor {
                pairs.append_pair("cursor", cursor);
            }
            if let Some(limit) = query.limit {
                pairs.append_pair("limit", &limit.to_string());
            }
        }
        let path = url[url::Position::BeforePath..].to_owned();
        decode_direct(&self.get(&path).await?)
    }

    /// Read the Hub operations overview (`GET /v1/stats`).
    pub async fn stats(&self) -> Result<StatsResponse, ClientError> {
        decode_direct(&self.get("/v1/stats").await?)
    }

    /// Submit one Task, authorizing it for execution (`POST /v1/tasks`).
    pub async fn create_task(
        &self,
        idempotency_key: &str,
        def: &TaskDefinition,
    ) -> Result<TaskRecord, ClientError> {
        let body = self
            .post("/v1/tasks", Some(idempotency_key), encode_json(def))
            .await?;
        let response: myrlet_protocol::SubmitTaskResponse = decode_direct(&body)?;
        Ok(response.task)
    }

    /// Create one Task as an editable `draft` without authorizing execution
    /// (`POST /v1/tasks/drafts`).
    pub async fn create_draft(
        &self,
        idempotency_key: &str,
        def: &TaskDefinition,
    ) -> Result<TaskRecord, ClientError> {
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
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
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
    /// A global reader receives the full record; a `worker`-tier Worker may receive a
    /// one-hop related summary instead.
    pub async fn get_task(&self, id: &TaskId) -> Result<TaskReadResponse, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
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
        if !id.is_valid_segment() || !myrlet_protocol::is_deliverable_id(artifact_id) {
            return Err(invalid_segment());
        }
        let url = format!(
            "{}/v1/tasks/{id}/deliverable/artifacts/{artifact_id}",
            self.base_url
        );
        let mut response = self
            .http
            .get(&url)
            .bearer_auth(&self.bearer)
            .send()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let body = response
                .bytes()
                .await
                .map_err(|error| ClientError::Transport(error.to_string()))?
                .to_vec();
            return Err(ClientError::from_http_response(status, &body));
        }
        let mut written = 0u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?
        {
            if written + chunk.len() as u64 > myrlet_protocol::MAX_ARTIFACT_BYTES {
                return Err(ClientError::Decode(
                    "Artifact download exceeds the maximum Artifact size".to_string(),
                ));
            }
            writer
                .write_all(&chunk)
                .await
                .map_err(|error| ClientError::Transport(error.to_string()))?;
            written += chunk.len() as u64;
        }
        writer
            .flush()
            .await
            .map_err(|error| ClientError::Transport(error.to_string()))?;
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
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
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
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/tasks/{id}/eligibility")).await?)
    }

    /// Apply edits to an unclaimed Task (`POST /v1/tasks/{id}`); no version fence.
    pub async fn update_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &PendingTaskUpdate,
    ) -> Result<TaskRecord, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/tasks/{id}");
        let body = self
            .post(&path, Some(idempotency_key), encode_json(req))
            .await?;
        decode_direct(&body)
    }

    /// Cancel any non-terminal Task (`POST /v1/tasks/{id}/cancel`).
    pub async fn cancel_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &CancelTaskRequest,
    ) -> Result<TaskRecord, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/tasks/{id}/cancel");
        let body = self
            .post(&path, Some(idempotency_key), encode_json(req))
            .await?;
        decode_direct(&body)
    }

    /// Finish a coordination-only Task (`POST /v1/tasks/{id}/finish`).
    pub async fn finish_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &FinishTaskRequest,
    ) -> Result<TaskRecord, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/tasks/{id}/finish");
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
    ) -> Result<TaskRecord, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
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
    pub async fn get_task_activity(
        &self,
        id: &TaskId,
        after: Option<u64>,
        limit: Option<usize>,
    ) -> Result<ActivityPage, ClientError> {
        if !id.is_valid_segment() {
            return Err(invalid_segment());
        }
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

    /// Authenticated `GET` returning the raw body on a 2xx status.
    pub(crate) async fn get(&self, path: &str) -> Result<Vec<u8>, ClientError> {
        self.exchange("GET", path, true, None, None).await
    }

    /// Authenticated `POST` with an explicit optional idempotency key and request body.
    pub(crate) async fn post(
        &self,
        path: &str,
        idempotency_key: Option<&str>,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, ClientError> {
        self.exchange("POST", path, true, idempotency_key, Some(body))
            .await
    }

    /// Resumable SSE stream (`GET /v1/events`), resuming from `cursor` when given.
    pub async fn open_events(&self, cursor: Option<u64>) -> Result<EventStream, ClientError> {
        let url = format!("{}/v1/events", self.base_url);
        let cursor = cursor.map(|seq| seq.to_string());
        transport::open_sse(&self.http, &url, &self.bearer, cursor.as_deref()).await
    }

    /// Send one request and map non-2xx responses onto typed [`ClientError`]s.
    pub(crate) async fn exchange(
        &self,
        method: &str,
        path: &str,
        authenticated: bool,
        idempotency_key: Option<&str>,
        body: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, ClientError> {
        let url = format!("{}{path}", self.base_url);
        let bearer = authenticated.then_some(self.bearer.as_str());
        let (status, body) =
            transport::send(&self.http, method, &url, bearer, idempotency_key, body).await?;
        if (200..300).contains(&status) {
            return Ok(body);
        }
        Err(ClientError::from_http_response(status, &body))
    }
}

/// Single-pass JSON decode into a canonical DTO (never routes through `serde_json::Value`).
pub fn decode_direct<R: DeserializeOwned>(body: &[u8]) -> Result<R, ClientError> {
    serde_json::from_slice(body).map_err(|error| ClientError::Decode(error.to_string()))
}

/// Reject an ID or capability name that is not one validated URL path segment.
///
/// Every ID and capability route interpolates its argument into the URL path, so each
/// value is checked against the protocol rule for its kind before that happens.
/// Percent-encoded dot segments (`%2e`, `%2e%2e`) fail every rule because `%` is never a
/// legal ID or capability character. The rejected value itself is never echoed.
pub(crate) fn invalid_segment() -> ClientError {
    ClientError::InvalidArgument(
        "the value must be a single identifier with no '/', '?', '#', whitespace, or dot segments"
            .to_string(),
    )
}

/// Require an absolute `http(s)` Hub URL with no query or fragment; trailing `/` is trimmed.
fn normalize_base_url(raw: &str) -> Result<String, ClientError> {
    let parsed = url::Url::parse(raw).map_err(|_| ClientError::InvalidUrl(raw.to_string()))?;
    let absolute = matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some();
    if !absolute || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ClientError::InvalidUrl(raw.to_string()));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}
