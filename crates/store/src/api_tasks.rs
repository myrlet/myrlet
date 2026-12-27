//! Async `HubStore` facade for Task, bundle, claim, read, and event operations.

use std::collections::{HashMap, HashSet};

#[cfg(any(test, feature = "test-support"))]
use protocol::EligibilityDiagnostics;
use protocol::{
    ActivityPage, ActivityUploadReceipt, ActivityUploadRequest, ArchiveReceipt,
    ArtifactUploadReceipt, CancelTaskRequest, CapabilityListResponse, ClaimNextRequest,
    ClaimTaskRequest, ClaimTaskResponse, GlobalSnapshot, HubEventEnvelope, LifecycleReceipt,
    LifecycleReport, LinkRegistrationReceipt, LinkRegistrationRequest, PendingTaskUpdate,
    RoundDetail, RoundPage, RoundResultReceipt, RoundResultReport, StatsResponse,
    TaskBundleImportRequest, TaskDefinition, TaskEligibility, TaskId, TaskListQuery,
    TaskListResponse, TaskReadResponse, TaskRecord, TaskTreeDirection, TaskTreeResponse,
    TriggerTaskRequest, UsageStatsQuery, UsageStatsResponse, WorkerId, WorkerMetricSampleRecord,
};

use crate::access::Coordinator;
use crate::archive::{ArchiveDownload, ArchiveFile};
use crate::deliverable::ArtifactDownload;
use crate::{
    activity, archive, bundle, capability, claim, commands, deliverable, reads, scoped,
    BundleOutcome, CancellationOutcome, HubStore, StoreError, TaskMutation, TriggerOutcome,
};

/// Rows changed by one [`HubStore::prune_retained`] sweep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionSweep {
    pub pairing_codes: usize,
    pub idempotency_keys: usize,
    /// Terminal Tasks marked Archived by this sweep.
    pub archived_tasks: usize,
    pub artifacts: usize,
    pub archives: usize,
}

store_facade! {
    conn,
    // Task management.
    create_task(idempotency_key: String, task: TaskDefinition, owner: Coordinator, now_ms: i64)
        -> TaskMutation
    {
        commands::create_task(conn, &idempotency_key, &task, &owner, now_ms)
    }
    create_draft(idempotency_key: String, task: TaskDefinition, owner: Coordinator, now_ms: i64)
        -> TaskMutation
    {
        commands::create_draft(conn, &idempotency_key, &task, &owner, now_ms)
    }
    trigger_task(idempotency_key: String, task_id: TaskId, request: TriggerTaskRequest, caller: Coordinator, now_ms: i64)
        -> TriggerOutcome
    {
        commands::trigger_task(conn, &idempotency_key, &task_id, &request, &caller, now_ms)
    }
    update_task(idempotency_key: String, task_id: TaskId, request: PendingTaskUpdate, caller: Coordinator, now_ms: i64)
        -> TaskMutation
    {
        commands::update_task(conn, &idempotency_key, &task_id, &request, &caller, now_ms)
    }
    import_bundle(idempotency_key: String, request: TaskBundleImportRequest, owner: Coordinator, now_ms: i64)
        -> BundleOutcome
    {
        bundle::import_bundle(conn, &idempotency_key, &request, &owner, now_ms)
    }
    cancel_task(idempotency_key: String, task_id: TaskId, request: CancelTaskRequest, caller: Coordinator, now_ms: i64)
        -> CancellationOutcome
    {
        commands::cancel_task(conn, &idempotency_key, &task_id, &request, &caller, now_ms)
    }
    control_target(task_id: TaskId, caller: Coordinator)
        -> commands::ControlTarget
    {
        commands::control_target(conn, &task_id, &caller)
    }
    take_ownership(idempotency_key: String, task_id: TaskId, caller: Coordinator, now_ms: i64)
        -> TaskMutation
    {
        commands::take_ownership(conn, &idempotency_key, &task_id, &caller, now_ms)
    }

    // Reads.
    get_task(task_id: TaskId) -> TaskRecord { reads::get_task(conn, &task_id) }
    get_task_tree(task_id: TaskId, direction: TaskTreeDirection, max_depth: u8, limit: usize)
        -> TaskTreeResponse
    {
        reads::get_task_tree(conn, &task_id, direction, max_depth, limit)
    }
    failed_task_ids() -> HashSet<TaskId> { reads::failed_task_ids(conn) }
    list_tasks(query: TaskListQuery) -> TaskListResponse { reads::list_tasks(conn, &query) }
    list_tasks_for_worker(worker_id: WorkerId, query: TaskListQuery)
        -> TaskListResponse
    {
        reads::list_tasks_for_worker(conn, &query, Some(&worker_id))
    }
    list_snapshot(online_map: HashSet<WorkerId>, latest_metrics: HashMap<WorkerId, WorkerMetricSampleRecord>, max_tasks: usize, now_ms: i64)
        -> GlobalSnapshot
    {
        reads::list_snapshot(conn, &online_map, &latest_metrics, max_tasks, now_ms)
    }
    stats(online_map: HashSet<WorkerId>, now_ms: i64) -> StatsResponse {
        crate::stats::stats(conn, &online_map, now_ms)
    }
    usage_stats(query: UsageStatsQuery, now_ms: i64) -> UsageStatsResponse {
        crate::usage_stats::usage_stats(conn, &query, now_ms)
    }
    prometheus_counts() -> crate::stats::PrometheusCounts {
        crate::stats::prometheus_counts(conn)
    }
    list_queued_tasks(after: Option<reads::QueuedCursor>, limit: usize) -> reads::QueuedPage {
        reads::list_queued_tasks(conn, after.as_ref(), limit)
    }
    queued_task_definition(task_id: TaskId) -> Option<protocol::TaskDefinition> {
        reads::queued_task_definition(conn, &task_id)
    }
    queued_positions(task_ids: Vec<TaskId>) -> Vec<reads::QueuedCursor> {
        reads::queued_positions(conn, &task_ids)
    }

    // Worker-scoped reads.
    worker_task_read(worker_id: WorkerId, task_id: TaskId) -> Option<TaskReadResponse> {
        scoped::task_read_for_worker(conn, &worker_id, &task_id)
    }
    worker_task_tree(worker_id: WorkerId, task_id: TaskId) -> Option<TaskTreeResponse> {
        scoped::task_tree_for_worker(conn, &worker_id, &task_id)
    }
    worker_task_activity(
        worker_id: WorkerId,
        task_id: TaskId,
        after: Option<u64>,
        limit: usize,
    ) -> Option<ActivityPage>
    {
        scoped::activity_for_worker(conn, &worker_id, &task_id, after, limit)
    }
    worker_task_rounds(worker_id: WorkerId, task_id: TaskId, after: Option<u32>, limit: usize)
        -> Option<RoundPage>
    {
        scoped::rounds_for_worker(conn, &worker_id, &task_id, after, limit)
    }
    worker_task_round(worker_id: WorkerId, task_id: TaskId, number: u32)
        -> Option<RoundDetail>
    {
        scoped::round_for_worker(conn, &worker_id, &task_id, number)
    }
    task_activity(task_id: TaskId, after: Option<u64>, limit: usize) -> ActivityPage {
        activity::read_activity(conn, &task_id, after, limit)
    }
    task_rounds(task_id: TaskId, after: Option<u32>, limit: usize) -> RoundPage {
        crate::rounds::read_rounds(conn, &task_id, after, limit)
    }
    task_round(task_id: TaskId, number: u32) -> RoundDetail {
        crate::rounds::read_round_detail(conn, &task_id, number)
    }
    worker_task_eligibility(worker_id: WorkerId, task_id: TaskId, online_map: HashSet<WorkerId>, now_ms: i64)
        -> Option<TaskEligibility>
    {
        scoped::eligibility_for_worker(conn, &worker_id, &task_id, &online_map, now_ms)
    }
    task_eligibility_diagnostics(task_id: TaskId, online_map: HashSet<WorkerId>, now_ms: i64)
        -> TaskEligibility
    {
        crate::eligibility::diagnose(conn, &task_id, &online_map, now_ms)
    }

    // Claim and Activity reporting.
    claim_task(worker_id: WorkerId, request: ClaimTaskRequest, now_ms: i64)
        -> (ClaimTaskResponse, Option<HubEventEnvelope>)
    {
        claim::claim_task(conn, &worker_id, &request, now_ms)
    }
    claim_task_with_capabilities(
        worker_id: WorkerId,
        request: ClaimTaskRequest,
        now_ms: i64,
    ) -> (ClaimTaskResponse, Option<HubEventEnvelope>)
    {
        claim::claim_task_with_capabilities(conn, &worker_id, &request, now_ms)
    }
    claim_next(worker_id: WorkerId, request: ClaimNextRequest, now_ms: i64)
        -> Option<(ClaimTaskResponse, Option<HubEventEnvelope>)>
    {
        claim::claim_next(conn, &worker_id, &request, now_ms)
    }
    record_activity(worker_id: WorkerId, task_id: TaskId, request: ActivityUploadRequest, now_ms: i64)
        -> (ActivityUploadReceipt, Vec<HubEventEnvelope>)
    {
        activity::record_activity(conn, &worker_id, &task_id, &request, now_ms)
    }
    report_lifecycle(
        worker_id: WorkerId,
        task_id: TaskId,
        report: LifecycleReport,
        now_ms: i64,
    ) -> (LifecycleReceipt, Vec<HubEventEnvelope>)
    {
        crate::lifecycle::record_lifecycle(conn, &worker_id, &task_id, &report, now_ms)
            .map(|mutation| (mutation.receipt, mutation.events))
    }
    report_lifecycle_notified(
        worker_id: WorkerId,
        task_id: TaskId,
        report: LifecycleReport,
        now_ms: i64,
    ) -> (LifecycleReceipt, Vec<HubEventEnvelope>, Vec<protocol::EventOccurrence>)
    {
        crate::lifecycle::record_lifecycle(conn, &worker_id, &task_id, &report, now_ms)
            .map(|mutation| (mutation.receipt, mutation.events, mutation.notifications))
    }
    record_round_result(
        worker_id: WorkerId,
        task_id: TaskId,
        number: u32,
        report: RoundResultReport,
        now_ms: i64,
    ) -> (RoundResultReceipt, Vec<HubEventEnvelope>)
    {
        crate::rounds::record_round_result_for_worker(conn, &worker_id, &task_id, number, &report, now_ms)
    }

    // Raw Harness stdout archive reporting and reads.
    verify_worker_credential(proof: crate::access::WorkerProof) -> () {
        proof.verify(conn).map(|_| ())
    }
    require_upload(worker_id:WorkerId,task_id:TaskId) -> () {
        crate::access::require_claimant(conn,&worker_id,&task_id)
    }
    publish_artifact(root:std::path::PathBuf,worker_id:WorkerId,task_id:TaskId,artifact_id:String,upload:deliverable::VerifiedArtifact,now_ms:i64) -> (ArtifactUploadReceipt,Option<HubEventEnvelope>) {
        deliverable::publish(conn,&root,&worker_id,&task_id,&artifact_id,upload,now_ms)
    }
    delete_artifact(
        root: std::path::PathBuf,
        worker_id: WorkerId,
        task_id: TaskId,
        artifact_id: String,
        now_ms: i64,
    ) -> Vec<HubEventEnvelope> {
        deliverable::delete_artifact(conn, &root, &worker_id, &task_id, &artifact_id, now_ms)
            .map(|event| event.into_iter().collect())
    }
    register_link(
        worker_id: WorkerId,
        task_id: TaskId,
        link_id: String,
        request: LinkRegistrationRequest,
        now_ms: i64,
    ) -> (LinkRegistrationReceipt, Vec<HubEventEnvelope>) {
        deliverable::register_link(conn, &worker_id, &task_id, &link_id, &request, now_ms)
            .map(|(receipt, event)| (receipt, event.into_iter().collect()))
    }
    delete_link(worker_id: WorkerId, task_id: TaskId, link_id: String, now_ms: i64)
        -> Vec<HubEventEnvelope>
    {
        deliverable::delete_link(conn, &worker_id, &task_id, &link_id, now_ms)
            .map(|event| event.into_iter().collect())
    }

    // Capability catalog.
    list_capabilities() -> CapabilityListResponse { capability::list_capabilities(conn) }
    add_capability(request: protocol::CreateCapabilityRequest, now_ms: i64)
        -> (protocol::CreateCapabilityResponse, HubEventEnvelope)
    {
        capability::add_capability(conn, &request, now_ms)
    }
    remove_capability(name: String, now_ms: i64)
        -> (protocol::RemoveCapabilityResponse, HubEventEnvelope)
    {
        capability::remove_capability(conn, &name, now_ms)
    }
}

impl HubStore {
    /// Publish one verified whole archive, atomically installing its private file first and
    /// then committing the metadata row.
    pub async fn publish_archive(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        upload: archive::VerifiedArchive,
        now_ms: i64,
    ) -> Result<(ArchiveReceipt, Option<HubEventEnvelope>), StoreError> {
        let root = self.archives_root.clone();
        self.db
            .call(move |conn| archive::publish(conn, &root, &worker_id, &task_id, upload, now_ms))
            .await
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
    ) -> Result<Option<ArchiveDownload>, StoreError> {
        let Some(archive) = self.open_archive(task_id).await? else {
            return Ok(None);
        };
        let download = tokio::task::spawn_blocking(move || archive::inflate_file(archive))
            .await
            .map_err(|_| StoreError::internal("archive decompression task failed"))??;
        Ok(Some(download))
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
        self.db
            .call(move |conn| {
                archive::prune_archives(conn, &archives_root, Some(archive_retention_ms), now_ms)
            })
            .await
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

    /// Query plan of the bounded related-page lookup.
    ///
    /// Test-only performance guard: see `scoped::explain_related_lookup`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn explain_related_lookup(
        &self,
        worker_id: &WorkerId,
        task_id: &TaskId,
    ) -> Result<Vec<String>, StoreError> {
        let (worker_id, task_id) = (worker_id.clone(), task_id.clone());
        self.db
            .call(move |conn| scoped::explain_related_lookup(conn, &worker_id, &task_id))
            .await
    }

    /// Query plan of the assignment-authorization lookup.
    ///
    /// Test-only performance guard: see `scoped::explain_assignment_lookup`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn explain_assignment_lookup(
        &self,
        worker_id: &WorkerId,
        task_id: &TaskId,
    ) -> Result<Vec<String>, StoreError> {
        let (worker_id, task_id) = (worker_id.clone(), task_id.clone());
        self.db
            .call(move |conn| scoped::explain_assignment_lookup(conn, &worker_id, &task_id))
            .await
    }

    /// Execute one SQL batch against the store connection.
    ///
    /// Test-support only: failure-injection tests use this to make a later query fail
    /// deterministically (for example by renaming a table the replay path reads).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn execute_test_sql(&self, sql: String) -> Result<(), StoreError> {
        self.db
            .call(move |conn| {
                conn.execute_batch(&sql)?;
                Ok(())
            })
            .await
    }

    /// Claimability of one Task, used for diagnostic reads.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn task_eligibility(&self, task_id: TaskId) -> Result<TaskEligibility, StoreError> {
        self.db
            .call(move |conn| {
                let row = crate::task_row::load_task(conn, &task_id)?;
                reads::eligibility(conn, &row, EligibilityDiagnostics::default())
            })
            .await
    }

    /// Oldest claimable Task IDs for one Worker's latest inventory.
    pub async fn claimable_for_worker(
        &self,
        worker_id: WorkerId,
        limit: usize,
        online_map: HashSet<WorkerId>,
    ) -> Result<Vec<TaskId>, StoreError> {
        self.db
            .call(move |conn| {
                let worker = crate::inventory::get_worker(
                    conn,
                    &worker_id,
                    &online_map,
                    &Default::default(),
                )?;
                if !worker.is_schedulable() {
                    return Ok(Vec::new());
                }
                reads::claimable_for_worker(conn, &worker_id, worker.inventory.as_ref(), limit)
            })
            .await
    }

    /// Current claim lifecycle position and open Round for one Worker's claimed Task.
    pub async fn claim_lifecycle_state(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
    ) -> Result<crate::lifecycle::ClaimLifecycleState, StoreError> {
        self.db
            .call(move |conn| crate::lifecycle::claim_lifecycle_state(conn, &worker_id, &task_id))
            .await
    }

    /// One page of claimable Task IDs for one Worker's latest inventory, strictly after
    /// `after`, with the cursor to continue from.
    pub async fn claimable_for_worker_page(
        &self,
        worker_id: WorkerId,
        after: Option<reads::QueuedCursor>,
        limit: usize,
        online_map: HashSet<WorkerId>,
    ) -> Result<reads::ClaimablePage, StoreError> {
        self.db
            .call(move |conn| {
                let worker = crate::inventory::get_worker(
                    conn,
                    &worker_id,
                    &online_map,
                    &Default::default(),
                )?;
                if !worker.is_schedulable() {
                    return Ok(reads::ClaimablePage::default());
                }
                reads::claimable_for_worker_page(
                    conn,
                    &worker_id,
                    worker.inventory.as_ref(),
                    after.as_ref(),
                    limit,
                )
            })
            .await
    }
}
