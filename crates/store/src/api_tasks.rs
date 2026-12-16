//! Async `HubStore` facade for Task, bundle, claim, read, and event operations.

use std::collections::HashSet;

#[cfg(any(test, feature = "test-support"))]
use protocol::EligibilityDiagnostics;
use protocol::{
    ActivityPage, ActivityUploadReceipt, ActivityUploadRequest, ArchiveReceipt,
    ArtifactUploadReceipt, CancelTaskRequest, CapabilityListResponse, ClaimTaskRequest,
    ClaimTaskResponse, GlobalSnapshot, HubEventEnvelope, LifecycleReceipt, LifecycleReport,
    LinkRegistrationReceipt, LinkRegistrationRequest, PendingTaskUpdate, RoundDetail, RoundPage,
    RoundResultReceipt, RoundResultReport, StatsResponse, TaskBundleImportRequest, TaskCursor,
    TaskDefinition, TaskEligibility, TaskId, TaskListQuery, TaskListResponse, TaskReadResponse,
    TaskRecord, TaskTreeDirection, TaskTreeResponse, TriggerTaskRequest, WorkerId,
};

use crate::access::Coordinator;
use crate::archive::ArchiveDownload;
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
    /// Raw Worker metric samples older than the retention boundary.
    pub metric_samples: usize,
}

store_facade! {
    conn,
    // Task coordination.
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
    due_draft_ids(now_ms: i64, after: Option<commands::DueDraftCursor>) -> commands::DueDraftPage {
        commands::due_draft_ids(conn, now_ms, after.as_ref())
    }
    trigger_due_draft(task_id: TaskId, now_ms: i64) -> Vec<HubEventEnvelope> {
        commands::trigger_due_draft(conn, &task_id, now_ms)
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
    list_tasks(query: TaskListQuery) -> TaskListResponse { reads::list_tasks(conn, &query) }
    list_tasks_for_worker(worker_id: WorkerId, query: TaskListQuery)
        -> TaskListResponse
    {
        reads::list_tasks_for_worker(conn, &query, Some(&worker_id))
    }
    list_snapshot(online_map: HashSet<WorkerId>, max_tasks: usize, now_ms: i64)
        -> GlobalSnapshot
    {
        reads::list_snapshot(conn, &online_map, max_tasks, now_ms)
    }
    stats(online_map: HashSet<WorkerId>, now_ms: i64) -> StatsResponse {
        crate::stats::stats(conn, &online_map, now_ms)
    }
    list_queued_tasks(after: Option<TaskCursor>, limit: usize) -> reads::QueuedPage {
        reads::list_queued_tasks(conn, after.as_ref(), limit)
    }

    // Worker-scoped reads.
    worker_task_read(worker_id: WorkerId, task_id: TaskId) -> Option<TaskReadResponse> {
        scoped::task_read_for_worker(conn, &worker_id, &task_id, &reads::Freshness::default())
    }
    worker_task_tree(worker_id: WorkerId, task_id: TaskId) -> Option<TaskTreeResponse> {
        scoped::task_tree_for_worker(conn, &worker_id, &task_id, &reads::Freshness::default())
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
    require_upload(worker_id:WorkerId,task_id:TaskId) -> () {
        crate::access::require_upload(conn,&worker_id,&task_id)
    }
    publish_archive(worker_id:WorkerId,task_id:TaskId,upload:archive::VerifiedArchive,now_ms:i64) -> (ArchiveReceipt,Option<HubEventEnvelope>) {
        archive::publish(conn,&worker_id,&task_id,upload,now_ms)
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
    /// Download one confirmed Task archive.
    ///
    /// The single-writer permit covers only loading the compressed prefix and its verified
    /// metadata. Decompression and hashing run on a blocking worker outside the permit, so a
    /// large archive download never stalls other store operations; a corrupt stored archive
    /// remains a concealed store error.
    pub async fn read_archive(
        &self,
        task_id: TaskId,
    ) -> Result<Option<ArchiveDownload>, StoreError> {
        let stored = self
            .db
            .call(move |conn| archive::load_confirmed_archive(conn, &task_id))
            .await?;
        let Some(stored) = stored else {
            return Ok(None);
        };
        let download = tokio::task::spawn_blocking(move || archive::inflate_archive(&stored))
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

    /// Run the periodic Hub sweep: trim expired bookkeeping rows, and mark
    /// terminal Tasks Archived. Never deletes Task-associated data; abandoned unconfirmed
    /// Artifact uploads are the one bounded exception.
    pub async fn prune_retained(
        &self,
        pairing_retention_ms: i64,
        idempotency_retention_ms: i64,
        artifacts_root: std::path::PathBuf,
        artifact_retention_ms: i64,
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
                let metric_samples =
                    crate::metrics::prune_samples(conn, now_ms, protocol::METRIC_RAW_RETENTION_MS)?;
                let artifacts = deliverable::prune_artifacts(
                    conn,
                    &artifacts_root,
                    now_ms,
                    artifact_retention_ms,
                )?;
                crate::admin::prune_device_requests(
                    conn,
                    now_ms,
                    protocol::DEVICE_TERMINAL_RETENTION_MS,
                )?;
                Ok(RetentionSweep {
                    pairing_codes,
                    idempotency_keys,
                    archived_tasks,
                    artifacts,
                    metric_samples,
                })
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
        task_id: &TaskId,
    ) -> Result<Vec<String>, StoreError> {
        let task_id = task_id.clone();
        self.db
            .call(move |conn| scoped::explain_related_lookup(conn, &task_id))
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
    #[cfg(any(test, feature = "test-support"))]
    pub async fn claimable_for_worker(
        &self,
        worker_id: WorkerId,
        limit: usize,
        online_map: HashSet<WorkerId>,
    ) -> Result<Vec<TaskId>, StoreError> {
        self.db
            .call(move |conn| {
                let worker = crate::inventory::get_worker(conn, &worker_id, &online_map)?;
                if !worker.is_schedulable() {
                    return Ok(Vec::new());
                }
                reads::claimable_for_worker(conn, &worker_id, worker.inventory.as_ref(), limit)
            })
            .await
    }
}
