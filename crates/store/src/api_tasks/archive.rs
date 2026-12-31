//! Archive publication and verified archive reads outside the single-writer permit.

use protocol::{ArchiveReceipt, HubEventEnvelope, TaskId, WorkerId};

use crate::archive::ArchiveFile;
use crate::{archive, HubStore, StoreError};

impl HubStore {
    /// Publish one verified whole archive: conflict checks and metadata commit run under the
    /// writer permit, while the private file install and directory sync run outside it.
    pub async fn publish_archive(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        upload: archive::VerifiedArchive,
        now_ms: i64,
    ) -> Result<(ArchiveReceipt, Option<HubEventEnvelope>), StoreError> {
        let root = self.archives_root.clone();
        let receipt = ArchiveReceipt {
            task_id: task_id.clone(),
            confirmed: true,
        };
        let publication = self.backup_gate.clone().read_owned().await;
        let prepared = self
            .db
            .call(move |conn| archive::prepare(conn, &root, &worker_id, &task_id, upload, now_ms))
            .await?;
        let ((prepared, needs_insert), _publication) = tokio::task::spawn_blocking(move || {
            archive::install(prepared).map(|installed| (installed, publication))
        })
        .await
        .map_err(|_| StoreError::internal("archive install task failed"))??;
        let event = self
            .db
            .call(move |conn| archive::confirm(conn, prepared, needs_insert))
            .await?;
        Ok((receipt, event))
    }

    /// Open one confirmed archive file for a streaming download, verifying its compressed
    /// stream and checksum outside the single-writer permit.
    pub async fn open_archive(&self, task_id: TaskId) -> Result<Option<ArchiveFile>, StoreError> {
        let metadata_task = task_id.clone();
        let metadata = self
            .db
            .call(move |conn| archive::load_metadata(conn, &metadata_task))
            .await?;
        let Some(metadata) = metadata else {
            return Ok(None);
        };
        let root = self.archives_root.clone();
        tokio::task::spawn_blocking(move || archive::open_verified(&root, &task_id, metadata))
            .await
            .map_err(|_| StoreError::internal("archive verification task failed"))?
    }

    /// Download one confirmed Task archive into memory; HTTP streaming uses `open_archive`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn read_archive(
        &self,
        task_id: TaskId,
    ) -> Result<Option<archive::ArchiveDownload>, StoreError> {
        let Some(archive) = self.open_archive(task_id).await? else {
            return Ok(None);
        };
        let download = tokio::task::spawn_blocking(move || archive::inflate_file(archive))
            .await
            .map_err(|_| StoreError::internal("archive decompression task failed"))??;
        Ok(Some(download))
    }
}
