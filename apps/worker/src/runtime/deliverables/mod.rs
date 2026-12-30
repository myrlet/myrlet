//! Worker-mediated Deliverable upload, retry, and reconciliation.
//!
//! Local intent survives transient failures. Retry each object as one PUT.

mod commands;
mod poll;

use std::path::Path;
use std::sync::Arc;

use execution::{LocalTaskRecord, PendingArtifact, PendingLink};
use protocol::{ArtifactRegistrationRequest, DeliverableOutcome, LinkRegistrationRequest, TaskId};

use super::{blocking, RuntimeCore};
use worker_sdk::reporting::ReportError;

/// Whether a failed write should keep the intent for a later poll or discard it.
enum Flow {
    /// The Hub acknowledged the requested operation.
    Confirmed,
    /// Retryable: the intent stays for a later poll.
    Retry,
    /// Permanent: the intent and any staged copy were discarded.
    Discard,
    /// The connection token was superseded; stop this pass and reconnect.
    Stale,
}

impl RuntimeCore {
    async fn sync_artifact(
        &self,
        task_id: &TaskId,
        artifact: &PendingArtifact,
        connection_id: &str,
    ) -> Flow {
        if artifact.remove_pending {
            let result = self
                .reporter
                .delete_artifact(Some(connection_id), task_id, &artifact.artifact_id)
                .await;
            let flow = self.removal_flow(task_id, connection_id, result);
            if matches!(flow, Flow::Confirmed | Flow::Discard) {
                self.drop_artifact(task_id, &artifact.artifact_id).await;
            }
            return flow;
        }
        if artifact.confirmed {
            return Flow::Retry;
        }
        let staged = Path::new(&artifact.staged_path);
        let file = match self.open_staged_artifact(task_id, artifact).await {
            Ok(file) => file,
            Err(flow) => return flow,
        };
        let metadata = ArtifactRegistrationRequest {
            name: artifact.name.clone(),
            media_type: artifact.media_type.clone(),
            size_bytes: artifact.size_bytes,
            sha256: artifact.sha256.clone(),
            source_round_number: artifact.source_round_number,
        };
        match self
            .reporter
            .put_artifact(
                Some(connection_id),
                task_id,
                &artifact.artifact_id,
                &metadata,
                file.into(),
            )
            .await
        {
            Ok(receipt)
                if receipt.confirmed
                    && receipt.task_id == *task_id
                    && receipt.artifact_id == artifact.artifact_id =>
            {
                self.confirm_artifact(task_id, &artifact.artifact_id, staged)
                    .await;
                Flow::Confirmed
            }
            Ok(_) => Flow::Retry,
            Err(error) => {
                let flow =
                    self.upload_flow(task_id, connection_id, artifact.source_round_number, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                }
                flow
            }
        }
    }

    /// Open the staged bytes only while they are still a regular file; a missing or
    /// non-regular copy is unrecoverable, while a transient metadata/open error retries.
    async fn open_staged_artifact(
        &self,
        task_id: &TaskId,
        artifact: &PendingArtifact,
    ) -> Result<tokio::fs::File, Flow> {
        let staged = Path::new(&artifact.staged_path);
        match staged_state(staged).await {
            Ok(true) => {}
            Ok(false) => {
                self.drop_artifact(task_id, &artifact.artifact_id).await;
                return Err(Flow::Discard);
            }
            Err(_) => return Err(Flow::Retry),
        }
        match protocol::open_private_read(staged) {
            Ok(file) => Ok(tokio::fs::File::from_std(file)),
            Err(error) => {
                tracing::debug!(%task_id, %error, "cannot open staged Artifact");
                Err(Flow::Retry)
            }
        }
    }

    async fn sync_link(&self, task_id: &TaskId, link: &PendingLink, connection_id: &str) -> Flow {
        if link.remove_pending {
            let result = self
                .reporter
                .delete_link(Some(connection_id), task_id, &link.link_id)
                .await;
            let flow = self.removal_flow(task_id, connection_id, result);
            if matches!(flow, Flow::Confirmed | Flow::Discard) {
                self.drop_link(task_id, &link.link_id).await;
            }
            return flow;
        }
        if link.registered {
            return Flow::Retry;
        }
        let request = LinkRegistrationRequest {
            title: link.title.clone(),
            url: link.url.clone(),
            source_round_number: link.source_round_number,
        };
        match self
            .reporter
            .put_link(Some(connection_id), task_id, &link.link_id, &request)
            .await
        {
            Ok(receipt) if receipt.task_id == *task_id && receipt.link_id == link.link_id => {
                self.confirm_link(task_id, &link.link_id).await;
                Flow::Confirmed
            }
            Ok(_) => Flow::Retry,
            Err(error) => {
                let flow =
                    self.upload_flow(task_id, connection_id, link.source_round_number, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_link(task_id, &link.link_id).await;
                }
                flow
            }
        }
    }

    /// Classify one Hub DELETE result. A target the Hub does not hold satisfies the removal.
    fn removal_flow(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        result: Result<(), ReportError>,
    ) -> Flow {
        match result {
            Ok(()) | Err(ReportError::Response { status: 404, .. }) => Flow::Confirmed,
            Err(error) => self.failure_flow(task_id, connection_id, &error),
        }
    }

    /// Classify one failed upload, preserving a source-Round intent the Hub has not yet seen.
    fn upload_flow(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        source_round_number: Option<u32>,
        error: &ReportError,
    ) -> Flow {
        if source_round_number.is_some() && is_unresolved_source_round(error) {
            Flow::Retry
        } else {
            self.failure_flow(task_id, connection_id, error)
        }
    }

    /// Classify one failed Deliverable write. The caller drops its own intent on `Discard`.
    ///
    /// `connection_id` is the token the write actually used, so a `StaleWrite` rejection can
    /// drop the superseded live session exactly as the other report paths do. The error's
    /// own field names the Task, not the token.
    fn failure_flow(&self, task_id: &TaskId, connection_id: &str, error: &ReportError) -> Flow {
        match error {
            ReportError::StaleWrite(_) => {
                self.stale_write(connection_id);
                Flow::Stale
            }
            ReportError::Response { status, .. } if is_permanent_response(*status) => {
                tracing::warn!(task = %task_id, %error, "the Hub permanently rejected a Deliverable operation; the intent is discarded");
                Flow::Discard
            }
            _ => {
                tracing::debug!(task = %task_id, %error, "Deliverable write deferred until the next poll");
                Flow::Retry
            }
        }
    }

    async fn confirm_artifact(&self, task_id: &TaskId, artifact_id: &str, staged: &Path) {
        let wanted = artifact_id.to_string();
        let updated = self
            .update_record(task_id, move |record| {
                if let Some(stored) = record
                    .deliverable_artifacts
                    .iter_mut()
                    .find(|stored| stored.artifact_id == wanted)
                {
                    stored.confirmed = true;
                    stored.remove_pending = false;
                }
            })
            .await;
        if updated.is_some_and(|record| {
            record
                .deliverable_artifacts
                .iter()
                .any(|artifact| artifact.artifact_id == artifact_id && artifact.confirmed)
        }) {
            let _ = tokio::fs::remove_file(staged).await;
        }
    }

    async fn drop_artifact(&self, task_id: &TaskId, artifact_id: &str) {
        if let Some(artifact) = self.store.get(task_id).and_then(|record| {
            record
                .deliverable_artifacts
                .into_iter()
                .find(|artifact| artifact.artifact_id == artifact_id)
        }) {
            let _ = tokio::fs::remove_file(&artifact.staged_path).await;
        }
        let wanted = artifact_id.to_string();
        let _ = self
            .update_record(task_id, move |record| {
                record
                    .deliverable_artifacts
                    .retain(|stored| stored.artifact_id != wanted);
            })
            .await;
    }

    async fn confirm_link(&self, task_id: &TaskId, link_id: &str) {
        let wanted = link_id.to_owned();
        let _ = self
            .update_record(task_id, move |record| {
                if let Some(stored) = record
                    .deliverable_links
                    .iter_mut()
                    .find(|stored| stored.link_id == wanted)
                {
                    stored.registered = true;
                }
            })
            .await;
    }

    async fn drop_link(&self, task_id: &TaskId, link_id: &str) {
        let wanted = link_id.to_string();
        let _ = self
            .update_record(task_id, move |record| {
                record
                    .deliverable_links
                    .retain(|stored| stored.link_id != wanted);
            })
            .await;
    }

    async fn update_record(
        &self,
        task_id: &TaskId,
        mutate: impl FnOnce(&mut LocalTaskRecord) + Send + 'static,
    ) -> Option<LocalTaskRecord> {
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), mutate).await {
            Ok(record) => record,
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "Deliverable intent was not saved");
                None
            }
        }
    }

    /// Reconcile one Artifact operation and report its exact Hub outcome.
    ///
    /// The caller holds the Task's Deliverable lock, so the intent it just persisted
    /// cannot be uploaded concurrently before this operation's outcome is known.
    pub(super) async fn sync_artifact_locked(
        &self,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> DeliverableOutcome {
        let Some(connection_id) = self.session.connection_id() else {
            return DeliverableOutcome::Pending;
        };
        let Some(artifact) = self.store.get(task_id).and_then(|record| {
            record
                .deliverable_artifacts
                .into_iter()
                .find(|artifact| artifact.artifact_id == artifact_id)
        }) else {
            return DeliverableOutcome::Pending;
        };
        sync_result(self.sync_artifact(task_id, &artifact, &connection_id).await)
    }

    /// Reconcile one Link operation and report its exact Hub outcome.
    ///
    /// The caller holds the Task's Deliverable lock.
    pub(super) async fn sync_link_locked(
        &self,
        task_id: &TaskId,
        link_id: &str,
    ) -> DeliverableOutcome {
        let Some(connection_id) = self.session.connection_id() else {
            return DeliverableOutcome::Pending;
        };
        let Some(link) = self.store.get(task_id).and_then(|record| {
            record
                .deliverable_links
                .into_iter()
                .find(|link| link.link_id == link_id)
        }) else {
            return DeliverableOutcome::Pending;
        };
        sync_result(self.sync_link(task_id, &link, &connection_id).await)
    }
}

/// Whether one Flow is a Hub acknowledgement, a retryable wait, or a permanent rejection.
fn sync_result(flow: Flow) -> DeliverableOutcome {
    match flow {
        Flow::Confirmed => DeliverableOutcome::Confirmed,
        Flow::Retry | Flow::Stale => DeliverableOutcome::Pending,
        Flow::Discard => DeliverableOutcome::Rejected,
    }
}

/// Whether a Hub HTTP status permanently rejects the Deliverable operation.
fn is_permanent_response(status: u16) -> bool {
    matches!(status, 400..=499) && !matches!(status, 408 | 429)
}

/// Whether the Hub has not yet observed the source Round captured by the pending intent.
///
/// The local Begin may still be queued for independent lifecycle submission, so the pending
/// Deliverable intent is retained instead of discarded. This never gates lifecycle.
fn is_unresolved_source_round(error: &ReportError) -> bool {
    matches!(
        error,
        ReportError::Response {
            status: 400,
            code: Some(code),
            field: Some(field),
            ..
        } if code == "InvalidInput" && field == "sourceRoundNumber"
    )
}

/// Whether the staged copy is a regular file a chunk read can use.
///
/// `Ok(false)` is a confirmed absence or a non-regular entry; `Err` is a metadata failure
/// that a later poll may recover from, so the caller keeps the intent.
async fn staged_state(path: &std::path::Path) -> std::io::Result<bool> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_permanent_response, is_unresolved_source_round, sync_result, Flow};
    use std::sync::Arc;

    use axum::{extract::Path, routing::put, Json, Router};
    use execution::{LocalTaskRecord, PendingLink, WorkerConfig};
    use protocol::{
        ensure_private_dir, write_private_file_atomic, DeliverableOutcome, ExecutorKind,
        MyrletHome, SlotId, TaskId, WorkerId,
    };
    use serde_json::{json, Value};
    use worker_sdk::credentials::WorkerCredentials;
    use worker_sdk::reporting::ReportError;

    use crate::runtime::WorkerRuntime;

    async fn mismatched_link_receipt(
        Path((task_id, link_id)): Path<(String, String)>,
        Json(_): Json<Value>,
    ) -> Json<Value> {
        let (task_id, link_id) = match link_id.as_str() {
            "lnk_wrong_task" => ("0000000000000002".to_owned(), link_id),
            "lnk_wrong_id" => (task_id, "lnk_other".to_owned()),
            _ => (task_id, link_id),
        };
        Json(json!({ "taskId": task_id, "linkId": link_id }))
    }

    #[tokio::test]
    async fn link_receipts_must_match_the_submitted_task_and_link_ids() {
        let app = Router::new().route(
            "/v1/worker/tasks/:task_id/deliverable/links/:link_id",
            put(mismatched_link_receipt),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub Hub");
        let hub_url = format!("http://{}", listener.local_addr().expect("stub address"));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve stub Hub");
        });

        let directory = tempfile::tempdir().expect("temp dir");
        let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
        ensure_private_dir(&home.worker_dir()).expect("worker dir");
        let yaml = format!(
            "hub: {hub_url}\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/true\n"
        );
        write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("config");
        let config = WorkerConfig::load(&home.worker_config()).expect("load config");
        let credentials = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "credential".to_owned(),
        };
        let runtime = WorkerRuntime::new(home.clone(), config, credentials).expect("runtime");
        let core = Arc::clone(&runtime.core);

        let task_id = TaskId::new("0000000000000001").unwrap();
        let task_dir = home.worker_tasks_dir().join(task_id.as_str());
        ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
        ensure_private_dir(&task_dir).expect("task dir");
        let mut record = LocalTaskRecord::new(
            task_id.clone(),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            task_dir,
        );
        record.deliverable_links = ["lnk_wrong_task", "lnk_wrong_id"]
            .into_iter()
            .map(|link_id| PendingLink {
                link_id: link_id.to_owned(),
                title: None,
                url: "https://example.com/report".to_owned(),
                source_round_number: None,
                registered: false,
                remove_pending: false,
            })
            .collect();
        core.store
            .register_if_absent(record)
            .expect("register task");

        for link in &core
            .store
            .get(&task_id)
            .expect("stored Task")
            .deliverable_links
        {
            let flow = core.sync_link(&task_id, link, "connection").await;
            assert!(
                matches!(flow, Flow::Retry),
                "a mismatched receipt must not confirm {}",
                link.link_id
            );
        }
        let stored = core.store.get(&task_id).expect("stored Task");
        assert!(
            stored.deliverable_links.iter().all(|link| !link.registered),
            "no mismatched Link receipt may mark the local intent registered"
        );

        server.abort();
    }

    #[test]
    fn only_hub_acknowledgement_confirms_a_local_operation() {
        assert_eq!(sync_result(Flow::Confirmed), DeliverableOutcome::Confirmed);
        assert_eq!(sync_result(Flow::Discard), DeliverableOutcome::Rejected);
        for flow in [Flow::Stale, Flow::Retry] {
            assert_eq!(sync_result(flow), DeliverableOutcome::Pending);
        }
    }

    #[test]
    fn permanent_deliverable_statuses_exclude_timeouts_and_rate_limits() {
        for status in [400, 401, 404, 409, 499] {
            assert!(is_permanent_response(status), "{status}");
        }
        for status in [408, 429, 500, 503] {
            assert!(!is_permanent_response(status), "{status}");
        }
    }

    #[test]
    fn only_an_unobserved_source_round_keeps_the_pending_deliverable_intent() {
        assert!(is_unresolved_source_round(&ReportError::Response {
            status: 400,
            code: Some("InvalidInput".into()),
            field: Some("sourceRoundNumber".into()),
            message: "localized wording never participates in classification".into(),
        }));
        for error in [
            ReportError::Response {
                status: 400,
                code: Some("InvalidInput".into()),
                field: Some("name".into()),
                message: "invalid input: the Artifact name must be a display basename".into(),
            },
            ReportError::Response {
                status: 400,
                code: Some("InvalidInput".into()),
                field: None,
                message: "invalid input: the source Round does not belong to this Task".into(),
            },
            ReportError::Response {
                status: 409,
                code: Some("InvalidInput".into()),
                field: Some("sourceRoundNumber".into()),
                message: "invalid input: the source Round does not belong to this Task".into(),
            },
            ReportError::Response {
                status: 400,
                code: Some("ArtifactConflict".into()),
                field: Some("sourceRoundNumber".into()),
                message: "invalid input: the source Round does not belong to this Task".into(),
            },
        ] {
            assert!(!is_unresolved_source_round(&error), "{error}");
        }
    }
}
