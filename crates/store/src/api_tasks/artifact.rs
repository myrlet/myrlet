//! Confirmed Artifact delete and download, and interrupted-publication recovery.

use std::path::{Path, PathBuf};

use protocol::{ArtifactUploadReceipt, HubEventEnvelope, TaskId, WorkerId};

use crate::deliverable::{self, ArtifactDownload, VerifiedArtifact};
use crate::{HubStore, StoreError};

impl HubStore {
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
        let _publication = self.artifact_publication_gate.read().await;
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

    /// Delete one confirmed Artifact under the backup and publication gates, then reconcile
    /// an orphan file if direct unlink failed.
    pub async fn delete_artifact(
        &self,
        root: PathBuf,
        worker_id: WorkerId,
        task_id: TaskId,
        artifact_id: String,
        now_ms: i64,
    ) -> Result<Vec<HubEventEnvelope>, StoreError> {
        let (events, cleanup_pending) = {
            let _backup = self.backup_gate.write().await;
            let _publication = self.artifact_publication_gate.write().await;
            let delete_root = root.clone();
            self.db
                .call(move |conn| {
                    let (event, pending) = deliverable::delete_artifact(
                        conn,
                        &delete_root,
                        &worker_id,
                        &task_id,
                        &artifact_id,
                        now_ms,
                    )?;
                    Ok::<_, StoreError>((event.into_iter().collect(), pending))
                })
                .await?
        };
        if cleanup_pending {
            self.reconcile_orphan_artifacts(root).await?;
        }
        Ok(events)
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
        artifacts_root: PathBuf,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let _publication = self.artifact_publication_gate.write().await;
        let scan_root = artifacts_root.clone();
        let orphans = tokio::task::spawn_blocking(move || {
            deliverable::reconcile_artifacts::cleanup_upload_temps(&scan_root)?;
            deliverable::reconcile_artifacts::orphan_candidates(&scan_root)
        })
        .await
        .map_err(|_| StoreError::internal("artifact reconcile task failed"))??;
        self.reconcile_unconfirmed_artifacts_locked(&artifacts_root, now_ms)
            .await?;
        self.reconcile_orphan_artifacts_locked(artifacts_root, orphans)
            .await
    }

    /// Bounded resident reconciliation used before retention deletes unconfirmed rows.
    pub(crate) async fn reconcile_unconfirmed_artifacts(
        &self,
        artifacts_root: PathBuf,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let _publication = self.artifact_publication_gate.write().await;
        self.reconcile_unconfirmed_artifacts_locked(&artifacts_root, now_ms)
            .await
    }

    async fn reconcile_unconfirmed_artifacts_locked(
        &self,
        artifacts_root: &Path,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let mut after = None;
        loop {
            let query_after = after.clone();
            let rows = self
                .db
                .call(move |conn| {
                    deliverable::reconcile_artifacts::list_unconfirmed(conn, query_after)
                })
                .await?;
            let Some(last) = rows.last().cloned() else {
                break;
            };
            let hash_root = artifacts_root.to_path_buf();
            let matched = tokio::task::spawn_blocking(move || {
                deliverable::reconcile_artifacts::matching_files(&hash_root, rows)
            })
            .await
            .map_err(|_| StoreError::internal("artifact reconcile task failed"))??;
            if !matched.is_empty() {
                self.db
                    .call(move |conn| {
                        deliverable::reconcile_artifacts::confirm(conn, &matched, now_ms)
                    })
                    .await?;
            }
            after = Some((last.created_at_ms, last.task_id, last.artifact_id));
        }
        Ok(())
    }

    async fn reconcile_orphan_artifacts(&self, artifacts_root: PathBuf) -> Result<(), StoreError> {
        let scan_root = artifacts_root.clone();
        let orphans = tokio::task::spawn_blocking(move || {
            deliverable::reconcile_artifacts::orphan_candidates(&scan_root)
        })
        .await
        .map_err(|_| StoreError::internal("artifact orphan scan task failed"))??;
        if orphans.is_empty() {
            return Ok(());
        }
        let _publication = self.artifact_publication_gate.write().await;
        self.reconcile_orphan_artifacts_locked(artifacts_root, orphans)
            .await
    }

    async fn reconcile_orphan_artifacts_locked(
        &self,
        artifacts_root: PathBuf,
        orphans: Vec<deliverable::reconcile_artifacts::OrphanCandidate>,
    ) -> Result<(), StoreError> {
        if orphans.is_empty() {
            return Ok(());
        }
        self.db
            .call(move |conn| {
                deliverable::reconcile_artifacts::remove_orphans(conn, &artifacts_root, &orphans)
                    .map(|_| ())
            })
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
