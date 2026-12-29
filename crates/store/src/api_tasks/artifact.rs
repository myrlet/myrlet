//! Confirmed Artifact delete and download, and interrupted-publication recovery.

use protocol::{ArtifactUploadReceipt, HubEventEnvelope, TaskId, WorkerId};

use crate::deliverable::{self, ArtifactDownload, VerifiedArtifact};
use crate::{HubStore, StoreError};

impl HubStore {
    /// Delete one confirmed Artifact under the backup gate, so an online backup can never
    /// snapshot its metadata row after the file has been unlinked.
    pub async fn delete_artifact(
        &self,
        root: std::path::PathBuf,
        worker_id: WorkerId,
        task_id: TaskId,
        artifact_id: String,
        now_ms: i64,
    ) -> Result<Vec<HubEventEnvelope>, StoreError> {
        let _backup = self.backup_gate.write().await;
        self.db
            .call(move |conn| {
                deliverable::delete_artifact(
                    conn,
                    &root,
                    &worker_id,
                    &task_id,
                    &artifact_id,
                    now_ms,
                )
                .map(|event| event.into_iter().collect())
            })
            .await
    }

    /// Publish one verified Artifact without holding the SQLite writer permit during file I/O.
    pub async fn publish_artifact(
        &self,
        root: std::path::PathBuf,
        worker_id: WorkerId,
        task_id: TaskId,
        artifact_id: String,
        upload: VerifiedArtifact,
        now_ms: i64,
    ) -> Result<(ArtifactUploadReceipt, Option<HubEventEnvelope>), StoreError> {
        let prepared = self
            .db
            .call(move |conn| {
                deliverable::prepare_artifact(
                    conn,
                    &root,
                    &worker_id,
                    &task_id,
                    &artifact_id,
                    upload,
                    now_ms,
                )
            })
            .await?;
        let prepared = tokio::task::spawn_blocking(move || deliverable::install_artifact(prepared))
            .await
            .map_err(|_| StoreError::internal("artifact install task failed"))??;
        let receipt = prepared.receipt.clone();
        let event = self
            .db
            .call(move |conn| deliverable::confirm_artifact(conn, &prepared))
            .await?;
        Ok((receipt, event))
    }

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
    ///
    /// Unconfirmed rows are read under the writer permit and released before any file
    /// hash. Matching updates take the permit again only for those rows.
    pub async fn reconcile_artifacts(
        &self,
        artifacts_root: std::path::PathBuf,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let rows = self
            .db
            .call(|conn| deliverable::reconcile_artifacts::list_unconfirmed(conn))
            .await?;
        let matched = tokio::task::spawn_blocking(move || {
            deliverable::reconcile_artifacts::matching_files(&artifacts_root, rows)
        })
        .await
        .map_err(|_| StoreError::internal("artifact reconcile task failed"))??;
        if matched.is_empty() {
            return Ok(());
        }
        self.db
            .call(move |conn| deliverable::reconcile_artifacts::confirm(conn, &matched, now_ms))
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use crate::HubStore;

    #[tokio::test]
    async fn reconcile_confirms_only_files_hashed_outside_the_writer() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("artifacts");
        protocol::ensure_private_dir(&root).unwrap();
        let store = HubStore::open_in_memory().unwrap();
        let task_id = "0000000000000001";
        let bytes = b"hello-artifact";
        let sha = protocol::sha256_hex(bytes);
        let task_dir = root.join(task_id);
        protocol::ensure_private_dir(&task_dir).unwrap();
        protocol::write_private_file_atomic(&task_dir.join("art_ok"), bytes).unwrap();
        let temp = root.join(format!(".myrlet-upload-{}", "a".repeat(24)));
        std::fs::write(&temp, b"partial").unwrap();
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600)).unwrap();
        let keep = root.join("keep.txt");
        std::fs::write(&keep, b"keep").unwrap();

        store
            .db
            .call({
                let sha = sha.clone();
                move |conn| {
                    conn.execute(
                        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, \
                         definition_json, status, created_at_ms, updated_at_ms) \
                         VALUES (?1, ?1, 0, 'general', 't', '{}', 'queued', 1, 1)",
                        [task_id],
                    )?;
                    for (id, digest) in [("art_ok", sha.as_str()), ("art_bad", "00")] {
                        conn.execute(
                            "INSERT INTO task_artifacts (task_id, artifact_id, name, media_type, \
                             size_bytes, sha256, created_at_ms) \
                             VALUES (?1, ?2, ?2, 'text/plain', ?3, ?4, 1)",
                            rusqlite::params![task_id, id, bytes.len() as i64, digest],
                        )?;
                    }
                    Ok(())
                }
            })
            .await
            .unwrap();

        store.reconcile_artifacts(root.clone(), 42).await.unwrap();
        assert!(
            !temp.exists(),
            "reserved upload temp is removed outside the writer"
        );
        assert_eq!(std::fs::read(&keep).unwrap(), b"keep");

        let confirmed = store
            .db
            .call(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT artifact_id, confirmed_at_ms FROM task_artifacts ORDER BY artifact_id",
                )?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await
            .unwrap();
        assert_eq!(
            confirmed,
            vec![
                ("art_bad".to_string(), None),
                ("art_ok".to_string(), Some(42)),
            ]
        );
    }
}
