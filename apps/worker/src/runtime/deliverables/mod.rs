//! Worker-mediated Deliverable upload, retry, and reconciliation.
//!
//! Every write is idempotent. The Hub owns the acknowledged Artifact prefix, so a retry
//! resumes from its receipt instead of a locally persisted offset. A pending intent is
//! persisted before the local receipt is returned, so a Worker restart resumes the same
//! operation. A permanent Hub rejection discards the intent (and staged copy) so a Task
//! directory can still settle; a transport or server failure keeps it for a later poll.
//!
//! Local command staging and reply construction live in [`commands`].

mod commands;

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use myrlet_protocol::{
    ArtifactChunkRequest, ArtifactRegistrationRequest, LinkRegistrationRequest, TaskId,
    MAX_ARTIFACT_CHUNK_BYTES,
};
use myrlet_worker::{LocalTaskRecord, PendingArtifact, PendingLink};

use super::{blocking, RuntimeCore};
use crate::reporting::ReportError;

/// Maximum Artifact chunks uploaded by one reconciliation pass.
const MAX_ARTIFACT_CHUNKS_PER_SYNC: usize = 16;

/// Whether a failed write should keep the intent for a later poll or discard it.
enum Flow {
    Retry,
    Discard,
    Stale,
}

impl RuntimeCore {
    /// Reconcile every pending Deliverable write for one Task.
    pub(super) async fn sync_deliverables(&self, record: &LocalTaskRecord, connection_id: &str) {
        for artifact in record.deliverable_artifacts.clone() {
            if matches!(
                self.sync_artifact(&record.task_id, &artifact, connection_id)
                    .await,
                Flow::Stale
            ) {
                return;
            }
        }
        for link in record.deliverable_links.clone() {
            if matches!(
                self.sync_link(&record.task_id, &link, connection_id).await,
                Flow::Stale
            ) {
                return;
            }
        }
    }

    async fn sync_artifact(
        &self,
        task_id: &TaskId,
        artifact: &PendingArtifact,
        connection_id: &str,
    ) -> Flow {
        if artifact.remove_pending {
            return match self
                .reporter
                .delete_artifact(connection_id, task_id, &artifact.artifact_id)
                .await
            {
                Ok(()) => {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                    Flow::Retry
                }
                Err(error) => {
                    let flow = self.failure_flow(task_id, &error);
                    if matches!(flow, Flow::Discard) {
                        self.drop_artifact(task_id, &artifact.artifact_id).await;
                    }
                    flow
                }
            };
        }
        if artifact.confirmed {
            return Flow::Retry;
        }

        let staged = Path::new(&artifact.staged_path);
        let registration = ArtifactRegistrationRequest {
            name: artifact.name.clone(),
            media_type: artifact.media_type.clone(),
            size_bytes: artifact.size_bytes,
            sha256: artifact.sha256.clone(),
        };
        let receipt = match self
            .reporter
            .put_artifact(connection_id, task_id, &artifact.artifact_id, &registration)
            .await
        {
            Ok(receipt) => receipt,
            Err(error) => {
                let flow = self.failure_flow(task_id, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                }
                return flow;
            }
        };
        if receipt.confirmed {
            self.confirm_artifact(task_id, &artifact.artifact_id, staged)
                .await;
            return Flow::Retry;
        }
        if !staged.is_file() {
            // The staged copy is gone, so this intent can never be completed. Drop it unless
            // the Hub already confirmed the bytes (handled above).
            self.drop_artifact(task_id, &artifact.artifact_id).await;
            return Flow::Retry;
        }

        let mut offset = receipt.received_bytes;
        let mut sent = 0usize;
        while offset < artifact.size_bytes {
            let remaining = artifact.size_bytes.saturating_sub(offset);
            let length = usize::try_from(remaining)
                .unwrap_or(MAX_ARTIFACT_CHUNK_BYTES)
                .min(MAX_ARTIFACT_CHUNK_BYTES);
            let path = staged.to_path_buf();
            let chunk = match read_chunk(path, offset, length).await {
                Ok(chunk) if !chunk.is_empty() => chunk,
                Ok(_) => {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                    return Flow::Retry;
                }
                Err(_) => {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                    return Flow::Retry;
                }
            };
            let request = ArtifactChunkRequest {
                offset,
                data_base64: base64::engine::general_purpose::STANDARD.encode(&chunk),
            };
            match self
                .reporter
                .post_artifact_chunk(connection_id, task_id, &artifact.artifact_id, &request)
                .await
            {
                Ok(next) => {
                    if next.confirmed {
                        self.confirm_artifact(task_id, &artifact.artifact_id, staged)
                            .await;
                        return Flow::Retry;
                    }
                    if next.received_bytes <= offset {
                        return Flow::Retry;
                    }
                    offset = next.received_bytes;
                    sent += 1;
                    if sent >= MAX_ARTIFACT_CHUNKS_PER_SYNC {
                        return Flow::Retry;
                    }
                }
                Err(error) => {
                    let flow = self.failure_flow(task_id, &error);
                    if matches!(flow, Flow::Discard) {
                        self.drop_artifact(task_id, &artifact.artifact_id).await;
                    }
                    return flow;
                }
            }
        }

        match self
            .reporter
            .finalize_artifact(connection_id, task_id, &artifact.artifact_id)
            .await
        {
            Ok(receipt) if receipt.confirmed => {
                self.confirm_artifact(task_id, &artifact.artifact_id, staged)
                    .await;
                Flow::Retry
            }
            Ok(_) => Flow::Retry,
            Err(error) => {
                let flow = self.failure_flow(task_id, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                }
                flow
            }
        }
    }

    async fn sync_link(&self, task_id: &TaskId, link: &PendingLink, connection_id: &str) -> Flow {
        if link.remove_pending {
            return match self
                .reporter
                .delete_link(connection_id, task_id, &link.link_id)
                .await
            {
                Ok(()) => {
                    self.drop_link(task_id, &link.link_id).await;
                    Flow::Retry
                }
                Err(error) => {
                    let flow = self.failure_flow(task_id, &error);
                    if matches!(flow, Flow::Discard) {
                        self.drop_link(task_id, &link.link_id).await;
                    }
                    flow
                }
            };
        }
        if link.registered {
            return Flow::Retry;
        }
        let request = LinkRegistrationRequest {
            title: link.title.clone(),
            url: link.url.clone(),
        };
        match self
            .reporter
            .put_link(connection_id, task_id, &link.link_id, &request)
            .await
        {
            Ok(_) => {
                let wanted = link.link_id.clone();
                self.update_record(task_id, move |record| {
                    if let Some(stored) = record
                        .deliverable_links
                        .iter_mut()
                        .find(|stored| stored.link_id == wanted)
                    {
                        stored.registered = true;
                    }
                })
                .await;
                Flow::Retry
            }
            Err(error) => {
                let flow = self.failure_flow(task_id, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_link(task_id, &link.link_id).await;
                }
                flow
            }
        }
    }

    /// Classify one failed Deliverable write. The caller drops its own intent on `Discard`.
    fn failure_flow(&self, task_id: &TaskId, error: &ReportError) -> Flow {
        if let ReportError::StaleWrite(token) = error {
            self.stale_write(token);
            return Flow::Stale;
        }
        if let ReportError::Response { status, code, .. } = error {
            // A 409 offset gap is resumable from the Hub-acknowledged prefix. Every other
            // 4xx is a permanent rejection: conflicting bytes, verification failure, a
            // collection limit, or an unknown Task. Keeping it would block cleanup forever.
            let permanent = match *status {
                409 => code.as_deref() != Some("ArtifactOffsetGap"),
                408 | 429 => false,
                400..=499 => true,
                _ => false,
            };
            if permanent {
                tracing::warn!(
                    task = %task_id,
                    %error,
                    "the Hub permanently rejected a Deliverable operation; the intent is discarded"
                );
                return Flow::Discard;
            }
        }
        tracing::debug!(task = %task_id, %error, "Deliverable write deferred until the next poll");
        Flow::Retry
    }

    async fn confirm_artifact(&self, task_id: &TaskId, artifact_id: &str, staged: &Path) {
        let _ = tokio::fs::remove_file(staged).await;
        let wanted = artifact_id.to_string();
        self.update_record(task_id, move |record| {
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
        tracing::info!(task = %task_id, artifact = artifact_id, "Artifact confirmed on the Hub");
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
        self.update_record(task_id, move |record| {
            record
                .deliverable_artifacts
                .retain(|stored| stored.artifact_id != wanted);
        })
        .await;
    }

    async fn drop_link(&self, task_id: &TaskId, link_id: &str) {
        let wanted = link_id.to_string();
        self.update_record(task_id, move |record| {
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
    ) {
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), mutate).await
        {
            tracing::warn!(task = %task_id, %error, "Deliverable intent was not saved");
        }
    }

    /// Force one reconciliation pass and report whether the Hub now holds the change.
    async fn sync_deliverables_now(&self, task_id: &TaskId) -> bool {
        let Some(connection_id) = self.session.connection_id() else {
            return false;
        };
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let Some(record) = self.store.get(task_id) else {
            return false;
        };
        self.sync_deliverables(&record, &connection_id).await;
        true
    }
}

/// Read one bounded Artifact chunk on the blocking pool.
async fn read_chunk(
    path: std::path::PathBuf,
    offset: u64,
    length: usize,
) -> std::io::Result<Vec<u8>> {
    tokio::task::spawn_blocking(move || {
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buffer = vec![0u8; length];
        let read = file.read(&mut buffer)?;
        buffer.truncate(read);
        Ok(buffer)
    })
    .await
    .map_err(std::io::Error::other)?
}
