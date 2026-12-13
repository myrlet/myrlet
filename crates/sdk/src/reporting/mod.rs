//! Hub HTTP calls the Worker makes: claim a Task, and reconcile Progress, Result, Activity,
//! and outcome-free Finish. Every write carries the Worker credential plus the current
//! `Myrlet-Connection-Id` token; a superseded token is `409 StaleWrite`.

mod error;

use error::claim_conflict;
pub use error::ReportError;

use protocol::{
    ActivityUploadReceipt, ActivityUploadRequest, ArchiveMetadata, ArchiveReceipt,
    ArtifactRegistrationRequest, ArtifactUploadReceipt, LinkRegistrationReceipt,
    LinkRegistrationRequest,
};
use protocol::{
    ClaimTaskRequest, ClaimTaskResponse, ErrorResponse, FinishReceipt, FinishReportRequest,
    ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest, TaskId,
    TaskReadResponse, TaskRecord, WorkerMetricsReportReceipt, WorkerMetricsReportRequest,
    WorkerResultView, CONNECTION_ID_HEADER,
};
use serde::Serialize;

/// Worker-authenticated HTTP reporter for one Hub.
#[derive(Clone)]
pub struct HubReporter {
    hub_url: String,
    bearer: String,
    http: reqwest::Client,
}

/// One gzip archive ready to upload: the exact uncompressed facts plus the compressed bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveUpload {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub compressed: Vec<u8>,
}

/// One staged Artifact ready to upload. The SDK owns no local Task record; it only needs
/// the registration metadata and the staged path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactUpload {
    pub artifact_id: String,
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub staged_path: std::path::PathBuf,
}

/// The Worker write path suffix for one Artifact.
fn artifact_endpoint(artifact_id: &str) -> String {
    format!("deliverable/artifacts/{artifact_id}")
}

impl HubReporter {
    pub fn new(
        hub_url: impl Into<String>,
        bearer: impl Into<String>,
        http: reqwest::Client,
    ) -> Self {
        Self {
            hub_url: hub_url.into(),
            bearer: bearer.into(),
            http,
        }
    }

    /// Ask the Hub to commit one claim. `Ok(None)` means this Worker lost the race.
    pub async fn claim(
        &self,
        connection_id: &str,
        request: &ClaimTaskRequest,
    ) -> Result<Option<ClaimTaskResponse>, ReportError> {
        let url = format!("{}/v1/worker/claim", self.base_url());
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.bearer)
            .header(CONNECTION_ID_HEADER, connection_id)
            .json(request);
        let (status, bytes) = receive(response).await?;
        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| ReportError::Decode(format!("invalid claim reply: {error}")));
        }
        if status.as_u16() == 409 {
            return claim_conflict(request.task_id.as_str(), &bytes);
        }
        Err(self.classify(request.task_id.as_str(), status.as_u16(), &bytes))
    }

    /// Relay the latest Progress value (`POST .../progress`).
    pub async fn post_progress(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        request: &ProgressReportRequest,
    ) -> Result<ProgressReceipt, ReportError> {
        request.validate()?;
        let body = self
            .post(connection_id, task_id, "progress", request)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Progress receipt: {error}")))
    }

    /// Upload Activity items, the run record, and the optional Summary
    /// (`POST .../activity`, upserted by `(taskId, seq)`).
    pub async fn post_activity(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        request: &ActivityUploadRequest,
    ) -> Result<ActivityUploadReceipt, ReportError> {
        let body = self
            .post(connection_id, task_id, "activity", request)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Activity receipt: {error}")))
    }

    /// Append one bounded batch of resource samples (`POST /v1/worker/metrics`).
    pub async fn post_metrics(
        &self,
        connection_id: &str,
        request: &WorkerMetricsReportRequest,
    ) -> Result<WorkerMetricsReportReceipt, ReportError> {
        let url = format!("{}/v1/worker/metrics", self.base_url());
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.bearer)
            .header(CONNECTION_ID_HEADER, connection_id)
            .json(request);
        let (status, bytes) = receive(response).await?;
        if !status.is_success() {
            return Err(self.classify("metrics", status.as_u16(), &bytes));
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| ReportError::Decode(format!("invalid metrics receipt: {error}")))
    }

    /// Serialized by the Task reconciliation lock.
    pub async fn post_finish(
        &self,
        connection_id: &str,
        task_id: &TaskId,
    ) -> Result<FinishReceipt, ReportError> {
        let body = self
            .post(connection_id, task_id, "finish", &FinishReportRequest {})
            .await?;
        let receipt: FinishReceipt = serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Finish receipt: {error}")))?;
        Ok(receipt)
    }

    /// Reconcile the Hub copy with the current local Result (`Some` writes, `None` clears).
    pub async fn post_result(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        request: &ResultReportRequest,
    ) -> Result<ResultReceipt, ReportError> {
        request.validate()?;
        let body = self.post(connection_id, task_id, "result", request).await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Result receipt: {error}")))
    }

    /// Read the Hub's current Result copy for one owned Task without writing.
    pub async fn get_result(&self, task_id: &TaskId) -> Result<WorkerResultView, ReportError> {
        let url = self.task_url(task_id, "result")?;
        let response = self.http.get(url).bearer_auth(&self.bearer);
        let (status, bytes) = receive(response).await?;
        if !status.is_success() {
            return Err(self.classify(task_id.as_str(), status.as_u16(), &bytes));
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| ReportError::Decode(format!("invalid result view: {error}")))
    }

    /// Read one claimed Task's Hub record, including its authoritative archive stamp.
    ///
    /// This is the existing Worker-scoped Task read; the Hub returns the full Task only to
    /// its claimant. `None` means the Task is outside this Worker's visibility.
    pub async fn get_task(&self, task_id: &TaskId) -> Result<Option<TaskRecord>, ReportError> {
        if !task_id.is_canonical() {
            return Err(ReportError::InvalidTaskId(task_id.to_string()));
        }
        let url = format!("{}/v1/tasks/{task_id}", self.base_url());
        let response = self.http.get(url).bearer_auth(&self.bearer);
        let (status, bytes) = receive(response).await?;
        if status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(self.classify(task_id.as_str(), status.as_u16(), &bytes));
        }
        let read: TaskReadResponse = serde_json::from_slice(&bytes)
            .map_err(|error| ReportError::Decode(format!("invalid task read: {error}")))?;
        Ok(match read {
            TaskReadResponse::Full { task, .. } => Some(task),
            TaskReadResponse::Related { .. } => None,
        })
    }

    async fn post<B: Serialize>(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        action: &str,
        body: &B,
    ) -> Result<bytes::Bytes, ReportError> {
        self.request(
            reqwest::Method::POST,
            connection_id,
            task_id,
            action,
            Some(body),
        )
        .await
    }

    /// One authenticated Worker write with an optional JSON body; returns the raw reply.
    async fn request<B: Serialize>(
        &self,
        method: reqwest::Method,
        connection_id: &str,
        task_id: &TaskId,
        action: &str,
        body: Option<&B>,
    ) -> Result<bytes::Bytes, ReportError> {
        let url = self.task_url(task_id, action)?;
        let mut builder = self
            .http
            .request(method, url)
            .bearer_auth(&self.bearer)
            .header(CONNECTION_ID_HEADER, connection_id);
        if let Some(body) = body {
            builder = builder.json(body);
        }
        self.send(task_id, builder).await
    }

    async fn send(
        &self,
        task_id: &TaskId,
        builder: reqwest::RequestBuilder,
    ) -> Result<bytes::Bytes, ReportError> {
        let (status, bytes) = receive(builder).await?;
        if !status.is_success() {
            return Err(self.classify(task_id.as_str(), status.as_u16(), &bytes));
        }
        Ok(bytes)
    }

    async fn put_bytes<T: serde::de::DeserializeOwned>(
        &self,
        connection: &str,
        id: &TaskId,
        resource: &str,
        meta: &impl Serialize,
        body: reqwest::Body,
    ) -> Result<T, ReportError> {
        let request = self
            .http
            .put(self.task_url(id, resource)?)
            .timeout(protocol::UPLOAD_TIMEOUT)
            .query(meta)
            .bearer_auth(&self.bearer)
            .header(CONNECTION_ID_HEADER, connection)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(body);
        let response = self.send(id, request).await?;
        serde_json::from_slice(&response).map_err(|e| ReportError::Decode(e.to_string()))
    }

    pub async fn put_archive(
        &self,
        connection: &str,
        id: &TaskId,
        archive: ArchiveUpload,
    ) -> Result<ArchiveReceipt, ReportError> {
        let meta = ArchiveMetadata {
            raw_length: archive.raw_length,
            raw_sha256: archive.raw_sha256,
        };
        self.put_bytes(connection, id, "archive", &meta, archive.compressed.into())
            .await
    }

    pub async fn put_artifact(
        &self,
        connection: &str,
        id: &TaskId,
        artifact: &ArtifactUpload,
    ) -> Result<ArtifactUploadReceipt, ReportError> {
        let file = protocol::open_private_read(&artifact.staged_path)
            .map_err(|e| ReportError::Local(e.to_string()))?;
        let meta = ArtifactRegistrationRequest {
            name: artifact.name.clone(),
            media_type: artifact.media_type.clone(),
            size_bytes: artifact.size_bytes,
            sha256: artifact.sha256.clone(),
        };
        self.put_bytes(
            connection,
            id,
            &artifact_endpoint(&artifact.artifact_id),
            &meta,
            tokio::fs::File::from_std(file).into(),
        )
        .await
    }

    /// Remove one pending or confirmed Artifact.
    pub async fn delete_artifact(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> Result<(), ReportError> {
        self.request::<()>(
            reqwest::Method::DELETE,
            connection_id,
            task_id,
            &artifact_endpoint(artifact_id),
            None,
        )
        .await
        .map(|_| ())
    }

    /// Register one Link.
    pub async fn put_link(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        link_id: &str,
        request: &LinkRegistrationRequest,
    ) -> Result<LinkRegistrationReceipt, ReportError> {
        let body = self
            .request(
                reqwest::Method::PUT,
                connection_id,
                task_id,
                &format!("deliverable/links/{link_id}"),
                Some(request),
            )
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Link receipt: {error}")))
    }

    /// Remove one Link.
    pub async fn delete_link(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        link_id: &str,
    ) -> Result<(), ReportError> {
        self.request::<()>(
            reqwest::Method::DELETE,
            connection_id,
            task_id,
            &format!("deliverable/links/{link_id}"),
            None,
        )
        .await
        .map(|_| ())
    }

    fn base_url(&self) -> &str {
        self.hub_url.trim_end_matches('/')
    }

    fn task_url(&self, task_id: &TaskId, action: &str) -> Result<String, ReportError> {
        if !task_id.is_canonical() {
            return Err(ReportError::InvalidTaskId(task_id.to_string()));
        }
        Ok(format!(
            "{}/v1/worker/tasks/{task_id}/{action}",
            self.base_url()
        ))
    }

    fn classify(&self, id: &str, status: u16, body: &[u8]) -> ReportError {
        match status {
            409 if serde_json::from_slice::<ErrorResponse>(body)
                .is_ok_and(|error| error.error == "StaleWrite") =>
            {
                ReportError::StaleWrite(id.to_owned())
            }
            401 | 403 => ReportError::Unauthorized,
            _ => {
                let parsed = serde_json::from_slice::<ErrorResponse>(body).ok();
                ReportError::Response {
                    status,
                    code: parsed.as_ref().map(|error| error.error.clone()),
                    message: parsed
                        .map(|error| error.message)
                        .unwrap_or_else(|| format!("Hub returned HTTP {status}")),
                }
            }
        }
    }
}

async fn receive(
    request: reqwest::RequestBuilder,
) -> Result<(reqwest::StatusCode, bytes::Bytes), ReportError> {
    let mut response = request.send().await.map_err(transport_error)?;
    let status = response.status();
    let limit = if status.is_success() {
        2 * 1024 * 1024
    } else {
        16 * 1024
    };
    let mut bytes = bytes::BytesMut::new();
    while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
        if chunk.len() > limit - bytes.len() {
            if !status.is_success() {
                return Ok((status, bytes::Bytes::new()));
            }
            return Err(ReportError::Decode(
                "Hub reply exceeds the response limit".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((status, bytes.freeze()))
}

fn transport_error(error: reqwest::Error) -> ReportError {
    ReportError::Transport(error.without_url().to_string())
}

#[cfg(test)]
mod tests {
    use super::{HubReporter, ReportError};

    #[test]
    fn only_a_superseded_connection_requests_reconnection() {
        let reporter = HubReporter::new("http://localhost", "token", reqwest::Client::new());
        assert!(matches!(
            reporter.classify(
                "BXEGG8W34WTZTRM8",
                409,
                br#"{"error":"StaleWrite","message":"superseded"}"#,
            ),
            ReportError::StaleWrite(_)
        ));
        for body in [
            br#"{"error":"StaleObservation","message":"older stamp"}"#.as_slice(),
            br#"{"error":"InvalidTransition","message":"conflict"}"#.as_slice(),
            b"invalid response".as_slice(),
        ] {
            assert!(matches!(
                reporter.classify("BXEGG8W34WTZTRM8", 409, body),
                ReportError::Response { status: 409, .. }
            ));
        }
    }
}
