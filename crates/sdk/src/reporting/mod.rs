//! Hub HTTP calls the Worker makes: claim a Task, reconcile Progress, Result, and Activity,
//! and submit the ordered per-Task lifecycle report. Every write carries the Worker
//! credential plus the current `Myrlet-Connection-Id` token; a superseded token is
//! `409 StaleWrite`.

mod error;

pub use error::ReportError;

use crate::http::{self, authenticated};

use protocol::{
    ActivityUploadReceipt, ActivityUploadRequest, ArchiveMetadata, ArchiveReceipt,
    ArtifactRegistrationRequest, ArtifactUploadReceipt, LinkRegistrationReceipt,
    LinkRegistrationRequest,
};
use protocol::{
    ClaimNextRequest, ClaimTaskRequest, ClaimTaskResponse, LifecycleReceipt, LifecycleReport,
    ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest, RoundResultReceipt,
    RoundResultReport, TaskId, TaskReadResponse, TaskRecord, WorkerResultView,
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

    /// Ask the Hub to commit one claim. A superseded connection rejects with
    /// [`ReportError::StaleWrite`]; any other conflict is a definite refusal.
    pub async fn claim(
        &self,
        connection_id: Option<&str>,
        request: &ClaimTaskRequest,
    ) -> Result<ClaimTaskResponse, ReportError> {
        let request_builder = authenticated(
            &self.http,
            reqwest::Method::POST,
            format!("{}/v1/worker/claim", self.base_url()),
            &self.bearer,
            connection_id,
        )
        .json(request);
        let (status, bytes) = receive(request_builder).await?;
        if status.is_success() {
            return decode_json(&bytes, "claim reply");
        }
        Err(ReportError::from_hub_response(
            request.task_id.as_str(),
            status.as_u16(),
            &bytes,
        ))
    }

    /// Relay the latest Progress value (`POST .../progress`).
    pub async fn post_progress(
        &self,
        connection_id: Option<&str>,
        task_id: &TaskId,
        request: &ProgressReportRequest,
    ) -> Result<ProgressReceipt, ReportError> {
        request.validate()?;
        let body = self
            .post(connection_id, task_id, "progress", request)
            .await?;
        decode_json(&body, "Progress receipt")
    }

    /// Upload Activity items, the run record, and the optional Summary
    /// (`POST .../activity`, upserted by `(taskId, seq)`).
    pub async fn post_activity(
        &self,
        connection_id: Option<&str>,
        task_id: &TaskId,
        request: &ActivityUploadRequest,
    ) -> Result<ActivityUploadReceipt, ReportError> {
        let body = self
            .post(connection_id, task_id, "activity", request)
            .await?;
        decode_json(&body, "Activity receipt")
    }

    /// Submit one ordered lifecycle report (`POST .../lifecycle`).
    ///
    /// The caller persists and serializes reports per Task. The Hub acknowledges `seq` and
    /// checks the stored digest when the same report is retried.
    pub async fn post_lifecycle(
        &self,
        connection_id: Option<&str>,
        task_id: &TaskId,
        report: &LifecycleReport,
    ) -> Result<LifecycleReceipt, ReportError> {
        report.validate()?;
        let body = self
            .post(connection_id, task_id, "lifecycle", report)
            .await?;
        decode_json(&body, "Lifecycle receipt")
    }

    /// Report Round-owned Result text and Usage. Independent of lifecycle and Activity.
    pub async fn post_round_result(
        &self,
        connection_id: Option<&str>,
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
        decode_json(&body, "Round result receipt")
    }

    /// Reconcile the Hub copy with the current local Result (`Some` writes, `None` clears).
    pub async fn post_result(
        &self,
        connection_id: Option<&str>,
        task_id: &TaskId,
        request: &ResultReportRequest,
    ) -> Result<ResultReceipt, ReportError> {
        request.validate()?;
        let body = self.post(connection_id, task_id, "result", request).await?;
        decode_json(&body, "Result receipt")
    }

    /// Read the Hub's current Result copy for one owned Task without writing.
    pub async fn get_result(&self, task_id: &TaskId) -> Result<WorkerResultView, ReportError> {
        let request = authenticated(
            &self.http,
            reqwest::Method::GET,
            self.task_url(task_id, "result"),
            &self.bearer,
            None,
        );
        let (status, bytes) = receive(request).await?;
        if !status.is_success() {
            return Err(ReportError::from_hub_response(
                task_id.as_str(),
                status.as_u16(),
                &bytes,
            ));
        }
        decode_json(&bytes, "result view")
    }

    /// Read one claimed Task's Hub record, including its authoritative archive stamp.
    ///
    /// This is the existing Worker-scoped Task read; the Hub returns the full Task only to
    /// its claimant. `None` means the Task is outside this Worker's visibility.
    pub async fn get_task(&self, task_id: &TaskId) -> Result<Option<TaskRecord>, ReportError> {
        let request = authenticated(
            &self.http,
            reqwest::Method::GET,
            format!("{}/v1/tasks/{task_id}", self.base_url()),
            &self.bearer,
            None,
        );
        let (status, bytes) = receive(request).await?;
        if status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(ReportError::from_hub_response(
                task_id.as_str(),
                status.as_u16(),
                &bytes,
            ));
        }
        let TaskReadResponse::Full { task, .. } = decode_json(&bytes, "task read")?;
        Ok(Some(task))
    }

    async fn post<B: Serialize>(
        &self,
        connection_id: Option<&str>,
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

    async fn request<B: Serialize>(
        &self,
        method: reqwest::Method,
        connection_id: Option<&str>,
        task_id: &TaskId,
        action: &str,
        body: Option<&B>,
    ) -> Result<bytes::Bytes, ReportError> {
        let mut builder = authenticated(
            &self.http,
            method,
            self.task_url(task_id, action),
            &self.bearer,
            connection_id,
        );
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
            return Err(ReportError::from_hub_response(
                task_id.as_str(),
                status.as_u16(),
                &bytes,
            ));
        }
        Ok(bytes)
    }

    async fn put_bytes<T: serde::de::DeserializeOwned>(
        &self,
        connection: Option<&str>,
        id: &TaskId,
        resource: &str,
        meta: &impl Serialize,
        body: reqwest::Body,
    ) -> Result<T, ReportError> {
        let request = authenticated(
            &self.http,
            reqwest::Method::PUT,
            self.task_url(id, resource),
            &self.bearer,
            connection,
        )
        .timeout(protocol::UPLOAD_TIMEOUT)
        .query(meta)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(body);
        let response = self.send(id, request).await?;
        decode_json(&response, "receipt")
    }

    pub async fn put_archive(
        &self,
        connection: &str,
        id: &TaskId,
        metadata: &ArchiveMetadata,
        compressed: bytes::Bytes,
    ) -> Result<ArchiveReceipt, ReportError> {
        self.put_bytes(Some(connection), id, "archive", metadata, compressed.into())
            .await
    }

    pub async fn put_artifact(
        &self,
        connection: Option<&str>,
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
        connection_id: Option<&str>,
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
        connection_id: Option<&str>,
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
        decode_json(&body, "Link receipt")
    }

    /// Remove one Link.
    pub async fn delete_link(
        &self,
        connection_id: Option<&str>,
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

    /// Claim the next eligible queued Task for this Slot (`Ok(None)` when none).
    pub async fn claim_next(
        &self,
        connection_id: Option<&str>,
        request: &ClaimNextRequest,
    ) -> Result<Option<ClaimTaskResponse>, ReportError> {
        let request_builder = authenticated(
            &self.http,
            reqwest::Method::POST,
            format!("{}/v1/worker/claim-next", self.base_url()),
            &self.bearer,
            connection_id,
        )
        .json(request);
        let (status, bytes) = receive(request_builder).await?;
        if status.as_u16() == 204 {
            return Ok(None);
        }
        if status.is_success() {
            let value: serde_json::Value = decode_json(&bytes, "claim reply")?;
            if value.get("claimed").is_some_and(serde_json::Value::is_null) {
                return Ok(None);
            }
            return serde_json::from_value(value)
                .map(Some)
                .map_err(|error| decode_error("claim reply", error));
        }
        Err(ReportError::from_hub_response(
            "claim-next",
            status.as_u16(),
            &bytes,
        ))
    }

    fn base_url(&self) -> &str {
        self.hub_url.trim_end_matches('/')
    }

    fn task_url(&self, task_id: &TaskId, action: &str) -> String {
        format!("{}/v1/worker/tasks/{task_id}/{action}", self.base_url())
    }
}

fn decode_json<T: serde::de::DeserializeOwned>(body: &[u8], what: &str) -> Result<T, ReportError> {
    serde_json::from_slice(body).map_err(|error| decode_error(what, error))
}

fn decode_error(what: &str, error: serde_json::Error) -> ReportError {
    ReportError::Decode(format!(
        "invalid {what}: {:?} at line {}, column {}",
        error.classify(),
        error.line(),
        error.column()
    ))
}

async fn receive(
    request: reqwest::RequestBuilder,
) -> Result<(reqwest::StatusCode, bytes::Bytes), ReportError> {
    http::receive(request).await.map_err(map_transport)
}

fn map_transport(error: http_transport::Error) -> ReportError {
    match error {
        http_transport::Error::Transport(message) => ReportError::Transport(message),
        other => ReportError::Decode(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_json, ReportError};

    #[test]
    fn decode_errors_keep_context_and_location_without_echoing_response_text() {
        let error = decode_json::<u8>(br#""private-marker""#, "receipt")
            .expect_err("the response value has the wrong type");
        for rendered in [error.to_string(), format!("{error:?}")] {
            assert!(!rendered.contains("private-marker"), "{rendered}");
            assert!(rendered.contains("receipt"), "{rendered}");
            assert!(rendered.contains("Data at line 1, column"), "{rendered}");
        }
    }

    #[test]
    fn only_a_superseded_connection_requests_reconnection() {
        assert!(matches!(
            ReportError::from_hub_response(
                "BXEGG8W34WTZTRM8",
                409,
                br#"{"error":"StaleWrite","message":"superseded"}"#,
            ),
            ReportError::StaleWrite(_)
        ));
        for body in [
            br#"{"error":"StaleObservation","message":"older stamp"}"#.as_slice(),
            br#"{"error":"InvalidTransition","message":"conflict"}"#.as_slice(),
            br#"{"error":"ArtifactConflict","message":"conflict"}"#.as_slice(),
            b"invalid response".as_slice(),
        ] {
            assert!(matches!(
                ReportError::from_hub_response("BXEGG8W34WTZTRM8", 409, body),
                ReportError::Response { status: 409, .. }
            ));
        }
        assert!(matches!(
            ReportError::from_hub_response(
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
