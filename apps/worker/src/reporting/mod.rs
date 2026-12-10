//! Hub HTTP calls the Worker makes: claim a Task, and reconcile Progress, Result, Activity,
//! and outcome-free Finish. Every write carries the Worker credential plus the current
//! `Myrlet-Connection-Id` token; a superseded token is `409 StaleWrite`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

mod error;

use error::claim_conflict;
pub use error::ReportError;

use protocol::{
    ActivityUploadReceipt, ActivityUploadRequest, ArchiveChunkReceipt, ArchiveChunkRequest,
    ArchiveFinalizeReceipt, ArchiveFinalizeRequest, ArtifactChunkRequest,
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

/// Duplicate-finish guard: one in-flight `/finish` per Task, released on drop.
struct FinishGuard {
    in_flight: Arc<Mutex<HashSet<TaskId>>>,
    task_id: TaskId,
}

impl Drop for FinishGuard {
    fn drop(&mut self) {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.task_id);
    }
}

/// Worker-authenticated HTTP reporter for one Hub.
#[derive(Clone)]
pub struct HubReporter {
    hub_url: String,
    bearer: String,
    http: reqwest::Client,
    in_flight_finish: Arc<Mutex<HashSet<TaskId>>>,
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
            in_flight_finish: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Ask the Hub to commit one claim. `Ok(None)` means this Worker lost the race.
    pub async fn claim(
        &self,
        connection_id: &str,
        request: &ClaimTaskRequest,
    ) -> Result<Option<ClaimTaskResponse>, ReportError> {
        let url = format!("{}/v1/workers/claim", self.base_url());
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.bearer)
            .header(CONNECTION_ID_HEADER, connection_id)
            .json(request)
            .send()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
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
            .json(request)
            .send()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        if !status.is_success() {
            return Err(self.classify("metrics", status.as_u16(), &bytes));
        }
        serde_json::from_slice(&bytes)
            .map_err(|error| ReportError::Decode(format!("invalid metrics receipt: {error}")))
    }

    /// Append one bounded chunk of the compressed stdout archive
    /// (`POST .../archive/chunks`). A repeated chunk at an acknowledged offset is safe.
    pub async fn post_archive_chunk(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        request: &ArchiveChunkRequest,
    ) -> Result<ArchiveChunkReceipt, ReportError> {
        let body = self
            .post(connection_id, task_id, "archive/chunks", request)
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid archive chunk receipt: {error}")))
    }

    /// Declare the uncompressed length and SHA-256 so the Hub verifies and confirms the one
    /// archive (`POST .../archive/finalize`).
    pub async fn finalize_archive(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        request: &ArchiveFinalizeRequest,
    ) -> Result<ArchiveFinalizeReceipt, ReportError> {
        let body = self
            .post(connection_id, task_id, "archive/finalize", request)
            .await?;
        serde_json::from_slice(&body).map_err(|error| {
            ReportError::Decode(format!("invalid archive finalize receipt: {error}"))
        })
    }

    /// Report end of handling (`POST .../finish`). `Ok(None)` means an identical report    /// is already in flight for this Task, so this call did not post anything.
    pub async fn post_finish(
        &self,
        connection_id: &str,
        task_id: &TaskId,
    ) -> Result<Option<FinishReceipt>, ReportError> {
        {
            let mut in_flight = self
                .in_flight_finish
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !in_flight.insert(task_id.clone()) {
                return Ok(None);
            }
        }
        let _guard = FinishGuard {
            in_flight: Arc::clone(&self.in_flight_finish),
            task_id: task_id.clone(),
        };
        let body = self
            .post(connection_id, task_id, "finish", &FinishReportRequest {})
            .await?;
        let receipt: FinishReceipt = serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Finish receipt: {error}")))?;
        Ok(Some(receipt))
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
        let response = self
            .http
            .get(url)
            .bearer_auth(&self.bearer)
            .send()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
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
        let response = self
            .http
            .get(url)
            .bearer_auth(&self.bearer)
            .send()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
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
    ) -> Result<Vec<u8>, ReportError> {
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
    ) -> Result<Vec<u8>, ReportError> {
        let url = self.task_url(task_id, action)?;
        let mut builder = self
            .http
            .request(method, url)
            .bearer_auth(&self.bearer)
            .header(CONNECTION_ID_HEADER, connection_id);
        if let Some(body) = body {
            builder = builder.json(body);
        }
        let response = builder
            .send()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| ReportError::Transport(error.to_string()))?;
        if !status.is_success() {
            return Err(self.classify(task_id.as_str(), status.as_u16(), &bytes));
        }
        Ok(bytes.to_vec())
    }

    /// Register or resume one Artifact; the receipt reports the acknowledged prefix.
    pub async fn put_artifact(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        artifact_id: &str,
        request: &ArtifactRegistrationRequest,
    ) -> Result<ArtifactUploadReceipt, ReportError> {
        let body = self
            .request(
                reqwest::Method::PUT,
                connection_id,
                task_id,
                &artifact_endpoint(artifact_id),
                Some(request),
            )
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Artifact receipt: {error}")))
    }

    /// Append one Artifact byte chunk.
    pub async fn post_artifact_chunk(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        artifact_id: &str,
        request: &ArtifactChunkRequest,
    ) -> Result<ArtifactUploadReceipt, ReportError> {
        let body = self
            .request(
                reqwest::Method::POST,
                connection_id,
                task_id,
                &format!("{}/chunks", artifact_endpoint(artifact_id)),
                Some(request),
            )
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Artifact receipt: {error}")))
    }

    /// Verify and publish one Artifact.
    pub async fn finalize_artifact(
        &self,
        connection_id: &str,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> Result<ArtifactUploadReceipt, ReportError> {
        let body = self
            .request(
                reqwest::Method::POST,
                connection_id,
                task_id,
                &format!("{}/finalize", artifact_endpoint(artifact_id)),
                Some(&serde_json::json!({})),
            )
            .await?;
        serde_json::from_slice(&body)
            .map_err(|error| ReportError::Decode(format!("invalid Artifact receipt: {error}")))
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
                        .unwrap_or_else(|| String::from_utf8_lossy(body).into_owned()),
                }
            }
        }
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
    }
}
