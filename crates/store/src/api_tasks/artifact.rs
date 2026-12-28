//! Confirmed Artifact download and interrupted-publication recovery.

use protocol::TaskId;

use crate::deliverable::ArtifactDownload;
use crate::{deliverable, HubStore, StoreError};

impl HubStore {
    /// Download one confirmed Artifact.
    ///
    /// Only the metadata row is read under the single-writer permit; the bounded file read
    /// and hash run outside it. A missing or unverifiable file stays a concealed `None`.
    pub async fn read_artifact(
        &self,
        root: std::path::PathBuf,
        task_id: TaskId,
        artifact_id: String,
    ) -> Result<Option<ArtifactDownload>, StoreError> {
        let metadata_task = task_id.clone();
        let metadata_artifact = artifact_id.clone();
        let metadata = self
            .db
            .call(move |conn| {
                deliverable::load_confirmed_artifact_metadata(
                    conn,
                    &metadata_task,
                    &metadata_artifact,
                )
            })
            .await?;
        let Some(metadata) = metadata else {
            return Ok(None);
        };
        tokio::task::spawn_blocking(move || {
            deliverable::read_artifact_file(&root, &task_id, &artifact_id, metadata)
        })
        .await
        .map_err(|_| StoreError::internal("artifact read task failed"))?
    }

    /// Recover interrupted publications before serving.
    pub async fn reconcile_artifacts(
        &self,
        artifacts_root: std::path::PathBuf,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db
            .call(move |conn| deliverable::reconcile_artifacts(conn, &artifacts_root, now_ms))
            .await
    }
}
