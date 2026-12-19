//! Hub HTTP calls the Worker makes: claim a Task, reconcile Progress, Result, and Activity,
//! and submit the ordered per-Task lifecycle report. Every write carries the Worker
//! credential plus the current `Myrlet-Connection-Id` token; a superseded token is
//! `409 StaleWrite`.

mod error;

use error::claim_conflict;
pub use error::ReportError;

use protocol::{
    ActivityUploadReceipt, ActivityUploadRequest, ArchiveMetadata, ArchiveReceipt,
    ArtifactRegistrationRequest, ArtifactUploadReceipt, LinkRegistrationReceipt,
    LinkRegistrationRequest,
};
use protocol::{
    ClaimNextRequest, ClaimTaskRequest, ClaimTaskResponse, ErrorResponse, LifecycleReceipt,
    LifecycleReport, ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest,
    RoundResultReceipt, RoundResultReport, TaskId, TaskReadResponse, TaskRecord, WorkerResultView,
    CONNECTION_ID_HEADER,
};
use serde::Serialize;

/// Worker-authenticated HTTP reporter for one Hub.
#[derive(Clone)]
pub struct HubReporter {
    hub_url: String,
    bearer: String,
    http: reqwest::Client,
}

/// The Worker write path suffix for one Artifact.
fn artifact_endpoint(artifact_id: &str) -> String {
    format!("deliverable/artifacts/{artifact_id}")
}

impl HubReporter {
    /// Raw constructor. The caller must pass a verified Hub origin, a credential bound to
    /// that origin, and an HTTP client enforcing the SDK transport policy (verified TLS, no
    /// redirects, no environment proxy). Prefer [`crate::setup::HubEndpoint::reporter`]
    /// unless the caller already enforces those preconditions.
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

    /// Submit one ordered lifecycle report (`POST .../lifecycle`).
    ///
    /// The caller persists and serializes reports per Task. The Hub acknowledges `seq` and
    /// checks the stored digest when the same report is retried.
    pub async fn post_lifecycle(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        report: &LifecycleReport,
    ) -> Result<LifecycleReceipt, ReportError> {
        report.validate()?;
        let body = self
            .post(connection_id, task_id, "lifecycle", report)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Lifecycle receipt: {error}")))
    }

    /// Report Round-owned Result text and Usage. Independent of lifecycle and Activity.
    pub async fn post_round_result(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        number: u32,
        report: &RoundResultReport,
    ) -> Result<RoundResultReceipt, ReportError> {
        let body = self
            .post(
                connection_id,
                task_id,
                &format!("rounds/{number}/result"),
                report,
            )
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Round result receipt: {error}")))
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
        let url = self.task_url(task_id, "result");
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
        self.request_with_connection(method, Some(connection_id), task_id, action, body)
            .await
    }

    async fn request_with_connection<B: Serialize>(
        &self,
        method: reqwest::Method,
        connection_id: Option<&str>,
        task_id: &TaskId,
        action: &str,
        body: Option<&B>,
    ) -> Result<bytes::Bytes, ReportError> {
        let url = self.task_url(task_id, action);
        let mut builder = self.http.request(method, url).bearer_auth(&self.bearer);
        if let Some(connection_id) = connection_id {
            builder = builder.header(CONNECTION_ID_HEADER, connection_id);
        }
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
        self.put_bytes_with_connection(Some(connection), id, resource, meta, body)
            .await
    }

    async fn put_bytes_with_connection<T: serde::de::DeserializeOwned>(
        &self,
        connection: Option<&str>,
        id: &TaskId,
        resource: &str,
        meta: &impl Serialize,
        body: reqwest::Body,
    ) -> Result<T, ReportError> {
        let mut builder = self
            .http
            .put(self.task_url(id, resource))
            .timeout(protocol::UPLOAD_TIMEOUT)
            .query(meta)
            .bearer_auth(&self.bearer);
        if let Some(connection) = connection {
            builder = builder.header(CONNECTION_ID_HEADER, connection);
        }
        let request = builder
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(body);
        let response = self.send(id, request).await?;
        serde_json::from_slice(&response).map_err(|e| ReportError::Decode(e.to_string()))
    }

    pub async fn put_archive(
        &self,
        connection: &str,
        id: &TaskId,
        metadata: &ArchiveMetadata,
        compressed: Vec<u8>,
    ) -> Result<ArchiveReceipt, ReportError> {
        self.put_bytes(connection, id, "archive", metadata, compressed.into())
            .await
    }

    pub async fn put_artifact(
        &self,
        connection: &str,
        id: &TaskId,
        artifact_id: &str,
        metadata: &ArtifactRegistrationRequest,
        body: reqwest::Body,
    ) -> Result<ArtifactUploadReceipt, ReportError> {
        self.put_bytes(
            connection,
            id,
            &artifact_endpoint(artifact_id),
            metadata,
            body,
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

    /// Direct pull-Worker claim of one explicit Task (no live WSS connection token).
    pub async fn claim_direct(
        &self,
        request: &ClaimTaskRequest,
        capabilities: &[String],
    ) -> Result<ClaimTaskResponse, ReportError> {
        let url = format!("{}/v1/worker/claim", self.base_url());
        let body = serde_json::json!({
            "taskId": request.task_id,
            "slotId": request.slot_id,
            "executorKind": request.executor_kind,
            "capabilities": capabilities,
        });
        let response = self.http.post(url).bearer_auth(&self.bearer).json(&body);
        let (status, bytes) = receive(response).await?;
        if status.is_success() {
            return serde_json::from_slice(&bytes)
                .map_err(|error| ReportError::Decode(format!("invalid claim reply: {error}")));
        }
        Err(self.classify(request.task_id.as_str(), status.as_u16(), &bytes))
    }

    /// Direct pull-Worker claim of the next eligible queued Task (`Ok(None)` when none).
    pub async fn claim_next_direct(
        &self,
        request: &ClaimNextRequest,
    ) -> Result<Option<ClaimTaskResponse>, ReportError> {
        let url = format!("{}/v1/worker/claim-next", self.base_url());
        let response = self.http.post(url).bearer_auth(&self.bearer).json(request);
        let (status, bytes) = receive(response).await?;
        if status.as_u16() == 204 {
            return Ok(None);
        }
        if status.is_success() {
            let value: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|error| ReportError::Decode(format!("invalid claim reply: {error}")))?;
            if value.get("claimed").is_some_and(serde_json::Value::is_null) {
                return Ok(None);
            }
            return serde_json::from_value(value)
                .map(Some)
                .map_err(|error| ReportError::Decode(format!("invalid claim reply: {error}")));
        }
        Err(self.classify("claim-next", status.as_u16(), &bytes))
    }

    /// Direct pull-Worker Progress report (no connection token).
    pub async fn post_progress_direct(
        &self,
        task_id: &TaskId,
        request: &ProgressReportRequest,
    ) -> Result<ProgressReceipt, ReportError> {
        request.validate()?;
        let body = self
            .post_with_connection(None, task_id, "progress", request)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Progress receipt: {error}")))
    }

    /// Direct pull-Worker ordered lifecycle report (no connection token).
    pub async fn post_lifecycle_direct(
        &self,
        task_id: &TaskId,
        report: &LifecycleReport,
    ) -> Result<LifecycleReceipt, ReportError> {
        report.validate()?;
        let body = self
            .post_with_connection(None, task_id, "lifecycle", report)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Lifecycle receipt: {error}")))
    }

    /// Direct pull-Worker Task Result reconciliation (no connection token).
    pub async fn post_result_direct(
        &self,
        task_id: &TaskId,
        request: &ResultReportRequest,
    ) -> Result<ResultReceipt, ReportError> {
        request.validate()?;
        let body = self
            .post_with_connection(None, task_id, "result", request)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Result receipt: {error}")))
    }

    /// Direct pull-Worker Round Result / Usage report (no connection token).
    pub async fn post_round_result_direct(
        &self,
        task_id: &TaskId,
        number: u32,
        report: &RoundResultReport,
    ) -> Result<RoundResultReceipt, ReportError> {
        let body = self
            .post_with_connection(None, task_id, &format!("rounds/{number}/result"), report)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Round result receipt: {error}")))
    }

    async fn post_with_connection<B: Serialize>(
        &self,
        connection_id: Option<&str>,
        task_id: &TaskId,
        action: &str,
        body: &B,
    ) -> Result<bytes::Bytes, ReportError> {
        self.request_with_connection(
            reqwest::Method::POST,
            connection_id,
            task_id,
            action,
            Some(body),
        )
        .await
    }

    /// Direct pull-Worker Artifact upload (no connection token).
    pub async fn put_artifact_direct(
        &self,
        task_id: &TaskId,
        artifact_id: &str,
        metadata: &ArtifactRegistrationRequest,
        bytes: Vec<u8>,
    ) -> Result<ArtifactUploadReceipt, ReportError> {
        self.put_bytes_with_connection(
            None,
            task_id,
            &artifact_endpoint(artifact_id),
            metadata,
            reqwest::Body::from(bytes),
        )
        .await
    }

    /// Direct pull-Worker Link registration (no connection token).
    pub async fn put_link_direct(
        &self,
        task_id: &TaskId,
        link_id: &str,
        request: &LinkRegistrationRequest,
    ) -> Result<LinkRegistrationReceipt, ReportError> {
        let body = self
            .request_with_connection(
                reqwest::Method::PUT,
                None,
                task_id,
                &format!("deliverable/links/{link_id}"),
                Some(request),
            )
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Link receipt: {error}")))
    }

    /// Direct pull-Worker Artifact removal (no connection token).
    pub async fn delete_artifact_direct(
        &self,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> Result<(), ReportError> {
        self.request_with_connection::<()>(
            reqwest::Method::DELETE,
            None,
            task_id,
            &artifact_endpoint(artifact_id),
            None,
        )
        .await
        .map(|_| ())
    }

    /// Direct pull-Worker Link removal (no connection token).
    pub async fn delete_link_direct(
        &self,
        task_id: &TaskId,
        link_id: &str,
    ) -> Result<(), ReportError> {
        self.request_with_connection::<()>(
            reqwest::Method::DELETE,
            None,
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

    fn task_url(&self, task_id: &TaskId, action: &str) -> String {
        format!("{}/v1/worker/tasks/{task_id}/{action}", self.base_url())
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
                    field: parsed.as_ref().and_then(|error| error.field.clone()),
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
    let response = request
        .send()
        .await
        .map_err(|error| map_transport(http_transport::Error::transport(error)))?;
    let status = response.status();
    let limit = if status.is_success() {
        2 * 1024 * 1024
    } else {
        16 * 1024
    };
    match http_transport::read_limited(response, limit).await {
        Ok(bytes) => Ok((status, bytes)),
        Err(http_transport::Error::ResponseTooLarge) if !status.is_success() => {
            Ok((status, bytes::Bytes::new()))
        }
        Err(error) => Err(map_transport(error)),
    }
}

fn map_transport(error: http_transport::Error) -> ReportError {
    match error {
        http_transport::Error::Transport(message) => ReportError::Transport(message),
        other => ReportError::Decode(other.to_string()),
    }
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
        assert!(matches!(
            reporter.classify(
                "BXEGG8W34WTZTRM8",
                400,
                br#"{"error":"InvalidInput","message":"m","field":"sourceRoundNumber"}"#,
            ),
            ReportError::Response {
                status: 400,
                code: Some(code),
                field: Some(field),
                ..
            } if code == "InvalidInput" && field == "sourceRoundNumber"
        ));
    }
}
