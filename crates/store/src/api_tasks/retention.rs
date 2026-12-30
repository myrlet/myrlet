//! Retention sweeps: expired bookkeeping rows, terminal Task archiving, and prune passes.

use super::RetentionSweep;
use crate::{archive, deliverable, HubStore, StoreError};

impl HubStore {
    /// Run the periodic Hub sweep with no archive retention configured.
    pub async fn prune_retained(
        &self,
        pairing_retention_ms: i64,
        idempotency_retention_ms: i64,
        artifacts_root: std::path::PathBuf,
        artifact_retention_ms: i64,
        now_ms: i64,
    ) -> Result<RetentionSweep, StoreError> {
        let archives_root = artifacts_root
            .parent()
            .map(|parent| parent.join("archives"))
            .unwrap_or_default();
        self.prune_retained_with_archive(
            pairing_retention_ms,
            idempotency_retention_ms,
            artifacts_root,
            artifact_retention_ms,
            archives_root,
            None,
            now_ms,
        )
        .await
    }

    /// Run the periodic Hub sweep: trim expired bookkeeping rows, mark terminal Tasks
    /// Archived, remove abandoned Artifact intents, and optionally prune old archive files
    /// while retaining their metadata audit row.
    #[allow(clippy::too_many_arguments)]
    pub async fn prune_retained_with_archive(
        &self,
        pairing_retention_ms: i64,
        idempotency_retention_ms: i64,
        artifacts_root: std::path::PathBuf,
        artifact_retention_ms: i64,
        archives_root: std::path::PathBuf,
        archive_retention_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<RetentionSweep, StoreError> {
        self.reconcile_unconfirmed_artifacts(artifacts_root.clone(), now_ms)
            .await?;
        let _prune = self.backup_gate.write().await;
        self.db
            .call(move |conn| {
                let pairing_codes =
                    crate::enrollment::prune_enrollment_codes(conn, now_ms, pairing_retention_ms)?;
                let idempotency_keys = crate::idempotency::prune_idempotency_keys(
                    conn,
                    now_ms,
                    idempotency_retention_ms,
                )?;
                let archived_tasks = crate::tasks::archive_terminal_tasks(conn, now_ms)?;
                let artifacts = deliverable::prune_artifacts(
                    conn,
                    &artifacts_root,
                    now_ms,
                    artifact_retention_ms,
                )?;
                let archives =
                    archive::prune_archives(conn, &archives_root, archive_retention_ms, now_ms)?;
                Ok(RetentionSweep {
                    pairing_codes,
                    idempotency_keys,
                    archived_tasks,
                    artifacts,
                    archives,
                })
            })
            .await
    }

    /// Prune expired archive files with an explicit retention interval (store-level helper).
    pub async fn prune_archives(
        &self,
        archives_root: std::path::PathBuf,
        archive_retention_ms: i64,
        now_ms: i64,
    ) -> Result<usize, StoreError> {
        let _prune = self.backup_gate.write().await;
        self.db
            .call(move |conn| {
                archive::prune_archives(conn, &archives_root, Some(archive_retention_ms), now_ms)
            })
            .await
    }
}
