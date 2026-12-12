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
use execution::{LocalTaskRecord, PendingArtifact, PendingLink};
use protocol::{
    ArtifactChunkRequest, ArtifactRegistrationRequest, DeliverableOutcome, LinkRegistrationRequest,
    TaskId, MAX_ARTIFACT_CHUNK_BYTES,
};

use super::{blocking, RuntimeCore};
use crate::reporting::ReportError;

/// Maximum Artifact chunks uploaded by one reconciliation pass.
const MAX_ARTIFACT_CHUNKS_PER_SYNC: usize = 16;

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
                    Flow::Confirmed
                }
                Err(error) if is_not_found(&error) => {
                    // The Hub holds no such Artifact, so the removal is satisfied.
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                    Flow::Confirmed
                }
                Err(error) => {
                    let flow = self.failure_flow(task_id, connection_id, &error);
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
                let flow = self.failure_flow(task_id, connection_id, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                }
                return flow;
            }
        };
        if receipt.confirmed {
            self.confirm_artifact(task_id, &artifact.artifact_id, staged)
                .await;
            return Flow::Confirmed;
        }
        // Probe the staged copy explicitly rather than through `is_file()`, which folds a
        // transient metadata error into "false" and would discard an intent that a later
        // poll could still complete. Only a confirmed missing or non-regular entry is
        // unrecoverable; the Artifact contract only ever stages a regular private file.
        match staged_state(staged).await {
            Ok(true) => {}
            Ok(false) => {
                self.drop_artifact(task_id, &artifact.artifact_id).await;
                return Flow::Discard;
            }
            Err(error) => {
                tracing::warn!(
                    task = %task_id,
                    %error,
                    "the staged Artifact could not be inspected; retrying on the next poll"
                );
                return Flow::Retry;
            }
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
                // A short read means the staged file no longer holds the declared bytes, so
                // the Artifact can never be published; drop it rather than retry forever.
                Ok(ChunkRead::Short) => {
                    tracing::warn!(
                        task = %task_id,
                        artifact = %artifact.artifact_id,
                        offset,
                        "the staged Artifact is truncated; the intent is discarded"
                    );
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                    return Flow::Discard;
                }
                // A missing (or no longer regular) staged file is equally unrecoverable: a
                // later poll cannot recreate it. This is the same disposition as the
                // precheck above, reached when the file disappears mid-upload.
                Ok(ChunkRead::Gone) => {
                    tracing::warn!(
                        task = %task_id,
                        artifact = %artifact.artifact_id,
                        offset,
                        "the staged Artifact disappeared; the intent is discarded"
                    );
                    self.drop_artifact(task_id, &artifact.artifact_id).await;
                    return Flow::Discard;
                }
                Ok(ChunkRead::Data(chunk)) => chunk,
                // A transient local read or join failure must not destroy the intent: keep it
                // for a later poll, exactly as a transport or server failure would.
                Err(error) => {
                    tracing::warn!(
                        task = %task_id,
                        %error,
                        "Artifact chunk read failed; retrying on the next poll"
                    );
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
                        return Flow::Confirmed;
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
                    let flow = self.failure_flow(task_id, connection_id, &error);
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
                Flow::Confirmed
            }
            Ok(_) => Flow::Retry,
            Err(error) => {
                let flow = self.failure_flow(task_id, connection_id, &error);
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
                    Flow::Confirmed
                }
                Err(error) if is_not_found(&error) => {
                    // The Hub holds no such Link, so the removal is satisfied.
                    self.drop_link(task_id, &link.link_id).await;
                    Flow::Confirmed
                }
                Err(error) => {
                    let flow = self.failure_flow(task_id, connection_id, &error);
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
                Flow::Confirmed
            }
            Err(error) => {
                let flow = self.failure_flow(task_id, connection_id, &error);
                if matches!(flow, Flow::Discard) {
                    self.drop_link(task_id, &link.link_id).await;
                }
                flow
            }
        }
    }

    /// Classify one failed Deliverable write. The caller drops its own intent on `Discard`.
    ///
    /// `connection_id` is the token the write actually used, so a `StaleWrite` rejection can
    /// drop the superseded live session exactly as the other report paths do. The error's
    /// own field names the Task, not the token.
    fn failure_flow(&self, task_id: &TaskId, connection_id: &str, error: &ReportError) -> Flow {
        if matches!(error, ReportError::StaleWrite(_)) {
            self.stale_write(connection_id);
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

    /// Reconcile one Artifact operation and report its exact Hub outcome.
    ///
    /// The caller holds the Task's reconciliation lock, so the intent it just persisted
    /// cannot be processed by the report loop before this operation's outcome is known.
    pub(super) async fn sync_artifact_locked(
        &self,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> DeliverableOutcome {
        let Some(connection_id) = self.session.connection_id() else {
            return DeliverableOutcome::Pending;
        };
        let Some(record) = self.store.get(task_id) else {
            return DeliverableOutcome::Pending;
        };
        let Some(artifact) = record
            .deliverable_artifacts
            .iter()
            .find(|artifact| artifact.artifact_id == artifact_id)
            .cloned()
        else {
            return DeliverableOutcome::Pending;
        };
        sync_result(self.sync_artifact(task_id, &artifact, &connection_id).await)
    }

    /// Reconcile one Link operation and report its exact Hub outcome.
    ///
    /// The caller holds the Task's reconciliation lock.
    pub(super) async fn sync_link_locked(
        &self,
        task_id: &TaskId,
        link_id: &str,
    ) -> DeliverableOutcome {
        let Some(connection_id) = self.session.connection_id() else {
            return DeliverableOutcome::Pending;
        };
        let Some(record) = self.store.get(task_id) else {
            return DeliverableOutcome::Pending;
        };
        let Some(link) = record
            .deliverable_links
            .iter()
            .find(|link| link.link_id == link_id)
            .cloned()
        else {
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

/// Whether the Hub reported that the target is absent.
fn is_not_found(error: &ReportError) -> bool {
    matches!(error, ReportError::Response { status: 404, .. })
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

/// What one bounded Artifact chunk read found.
enum ChunkRead {
    /// The requested bytes; a legitimate partial read at the end of the file is `Data`.
    Data(Vec<u8>),
    /// The file ended before `offset`, so the staged copy is shorter than declared.
    Short,
    /// The staged file is missing or no longer a regular file.
    Gone,
}

/// Read one bounded Artifact chunk on the blocking pool.
///
/// Only errors that a later poll could not recover from are turned into [`ChunkRead::Short`]
/// or [`ChunkRead::Gone`]; an interrupted or otherwise transient read stays an `Err`, so the
/// caller keeps the intent instead of discarding an operation that might still succeed.
async fn read_chunk(
    path: std::path::PathBuf,
    offset: u64,
    length: usize,
) -> std::io::Result<ChunkRead> {
    tokio::task::spawn_blocking(move || {
        // A non-`NotFound` metadata failure (permissions, an I/O error) is transient until
        // proven otherwise: it is reported as an error so the intent is preserved.
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_file() => return Ok(ChunkRead::Gone),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ChunkRead::Gone)
            }
            Err(error) => return Err(error),
        }
        let mut file = std::fs::File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buffer = vec![0u8; length];
        // Read until the request is satisfied or the file genuinely ends; a short `read` may
        // be a legitimate partial read, never automatically a truncation.
        let mut filled = 0usize;
        while filled < length {
            match file.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(read) => filled += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        if filled == 0 {
            // No bytes at or after `offset`: the file is shorter than the declared size.
            return Ok(ChunkRead::Short);
        }
        buffer.truncate(filled);
        Ok(ChunkRead::Data(buffer))
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::staged_state;

    /// The staged-copy probe separates a confirmed absence from a transient metadata
    /// failure: only the former may discard the intent, so a permissions or I/O error must
    /// surface as `Err` rather than as "not a regular file".
    #[tokio::test]
    async fn a_staged_copy_probe_distinguishes_absence_from_a_transient_failure() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.bin");
        assert!(
            !staged_state(&missing).await.unwrap(),
            "a missing staged copy is confirmed absent"
        );

        let regular = directory.path().join("regular.bin");
        std::fs::write(&regular, b"bytes").unwrap();
        assert!(staged_state(&regular).await.unwrap());

        let directory_entry = directory.path().join("entry");
        std::fs::create_dir(&directory_entry).unwrap();
        assert!(
            !staged_state(&directory_entry).await.unwrap(),
            "a non-regular entry can never publish"
        );

        // A metadata failure that is not `NotFound` is transient, never treated as absence.
        let unreadable_parent = directory.path().join("blocked");
        std::fs::create_dir(&unreadable_parent).unwrap();
        std::fs::write(unreadable_parent.join("staged.bin"), b"bytes").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&unreadable_parent, std::fs::Permissions::from_mode(0o000))
                .unwrap();
            // SAFETY: geteuid takes no arguments and only reads the process credential.
            if unsafe { libc::geteuid() } != 0 {
                assert!(
                    staged_state(&unreadable_parent.join("staged.bin"))
                        .await
                        .is_err(),
                    "a metadata failure is transient, not a confirmed absence"
                );
            }
            std::fs::set_permissions(&unreadable_parent, std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
    }
}
