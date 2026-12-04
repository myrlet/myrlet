//! Async `HubStore` facade for Task, bundle, claim, read, and event operations.

use std::collections::HashSet;

#[cfg(any(test, feature = "test-support"))]
use myrlet_protocol::EligibilityDiagnostics;
use myrlet_protocol::{
    ActivityPage, ActivityUploadReceipt, ActivityUploadRequest, ArchiveChunkReceipt,
    ArchiveChunkRequest, ArchiveFinalizeReceipt, ArchiveFinalizeRequest, CancelTaskRequest,
    CapabilityListResponse, ClaimTaskRequest, ClaimTaskResponse, FinishTaskRequest, GlobalSnapshot,
    HubEventEnvelope, PendingTaskUpdate, StatsResponse, TaskBundleImportRequest, TaskCursor,
    TaskDefinition, TaskEligibility, TaskId, TaskListQuery, TaskListResponse, TaskReadResponse,
    TaskRecord, TaskTreeDirection, TaskTreeResponse, WorkerId,
};

use crate::access::CoordinationCredential;
use crate::archive::ArchiveDownload;
use crate::{
    activity, archive, bundle, capability, claim, commands, events, reads, scoped, BundleOutcome,
    CancellationOutcome, HubStore, StoreError, TaskMutation,
};

/// Rows deleted by one [`HubStore::prune_retained`] sweep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionSweep {
    pub events: usize,
    pub pairing_codes: usize,
    pub idempotency_keys: usize,
    pub archives: usize,
}

store_facade! {
    conn,
    // Events.
    latest_seq() -> u64 { events::latest_seq(conn) }
    list_events_after(after_seq: u64, limit: usize, retention_window: usize)
        -> Vec<HubEventEnvelope>
    {
        events::list_events_after(conn, after_seq, limit, retention_window)
    }

    // Task coordination.
    create_task(idempotency_key: String, task: TaskDefinition, owner: Option<CoordinationCredential>, now_ms: i64)
        -> TaskMutation
    {
        commands::create_task(conn, &idempotency_key, &task, owner.as_ref(), now_ms)
    }
    update_task(idempotency_key: String, task_id: TaskId, request: PendingTaskUpdate, caller: Option<CoordinationCredential>, now_ms: i64)
        -> TaskMutation
    {
        commands::update_task(conn, &idempotency_key, &task_id, &request, caller.as_ref(), now_ms)
    }
    import_bundle(idempotency_key: String, request: TaskBundleImportRequest, owner: Option<CoordinationCredential>, now_ms: i64)
        -> BundleOutcome
    {
        bundle::import_bundle(conn, &idempotency_key, &request, owner.as_ref(), now_ms)
    }
    cancel_task(idempotency_key: String, task_id: TaskId, request: CancelTaskRequest, caller: Option<CoordinationCredential>, now_ms: i64)
        -> CancellationOutcome
    {
        commands::cancel_task(conn, &idempotency_key, &task_id, &request, caller.as_ref(), now_ms)
    }
    finish_coordination_task(idempotency_key: String, task_id: TaskId, request: FinishTaskRequest, caller: Option<CoordinationCredential>, now_ms: i64)
        -> TaskMutation
    {
        commands::finish_coordination_task(conn, &idempotency_key, &task_id, &request, caller.as_ref(), now_ms)
    }
    take_ownership(idempotency_key: String, task_id: TaskId, caller: Option<CoordinationCredential>, now_ms: i64)
        -> TaskMutation
    {
        commands::take_ownership(conn, &idempotency_key, &task_id, caller.as_ref(), now_ms)
    }

    // Reads.
    get_task(task_id: TaskId) -> TaskRecord { reads::get_task(conn, &task_id) }
    get_task_tree(task_id: TaskId, direction: TaskTreeDirection, max_depth: u8, limit: usize)
        -> TaskTreeResponse
    {
        reads::get_task_tree(conn, &task_id, direction, max_depth, limit)
    }
    list_tasks(query: TaskListQuery) -> TaskListResponse { reads::list_tasks(conn, &query) }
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
        scoped::task_read_for_worker(conn, &worker_id, &task_id)
    }
    worker_task_tree(worker_id: WorkerId, task_id: TaskId) -> Option<TaskTreeResponse> {
        scoped::task_tree_for_worker(conn, &worker_id, &task_id)
    }
    worker_task_activity(worker_id: WorkerId, task_id: TaskId, after: Option<u64>, limit: usize)
        -> Option<ActivityPage>
    {
        scoped::activity_for_worker(conn, &worker_id, &task_id, after, limit)
    }
    task_activity(task_id: TaskId, after: Option<u64>, limit: usize) -> ActivityPage {
        activity::read_activity(conn, &task_id, after, limit)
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
        -> (ActivityUploadReceipt, Option<HubEventEnvelope>)
    {
        activity::record_activity(conn, &worker_id, &task_id, &request, now_ms)
    }

    // Raw Harness stdout archive reporting and reads.
    record_archive_chunk(
        worker_id: WorkerId,
        task_id: TaskId,
        request: ArchiveChunkRequest,
        now_ms: i64,
    ) -> ArchiveChunkReceipt {
        archive::record_archive_chunk(conn, &worker_id, &task_id, &request, now_ms)
    }
    finalize_archive(
        worker_id: WorkerId,
        task_id: TaskId,
        request: ArchiveFinalizeRequest,
        now_ms: i64,
        retention_ms: i64,
    ) -> (ArchiveFinalizeReceipt, Option<HubEventEnvelope>) {
        archive::finalize_archive(conn, &worker_id, &task_id, &request, now_ms, retention_ms)
    }
    read_archive(task_id: TaskId) -> Option<ArchiveDownload> {
        archive::read_archive(conn, &task_id)
    }
    archive_confirmed(task_id: TaskId) -> bool {
        archive::archive_confirmed(conn, &task_id)
    }

    // Capability catalog.
    list_capabilities() -> CapabilityListResponse { capability::list_capabilities(conn) }
    add_capability(request: myrlet_protocol::CreateCapabilityRequest, now_ms: i64)
        -> (myrlet_protocol::CreateCapabilityResponse, HubEventEnvelope)
    {
        capability::add_capability(conn, &request, now_ms)
    }
    remove_capability(name: String, now_ms: i64)
        -> (myrlet_protocol::RemoveCapabilityResponse, HubEventEnvelope)
    {
        capability::remove_capability(conn, &name, now_ms)
    }
}

impl HubStore {
    /// Trim the event log and expired bookkeeping rows; returns the per-table counts.
    pub async fn prune_retained(
        &self,
        event_window: usize,
        pairing_retention_ms: i64,
        idempotency_retention_ms: i64,
        archive_retention_ms: i64,
        now_ms: i64,
    ) -> Result<RetentionSweep, StoreError> {
        self.db
            .call(move |conn| {
                let events = events::prune_events(conn, event_window)?;
                let pairing_codes =
                    crate::enrollment::prune_enrollment_codes(conn, now_ms, pairing_retention_ms)?;
                let idempotency_keys = crate::idempotency::prune_idempotency_keys(
                    conn,
                    now_ms,
                    idempotency_retention_ms,
                )?;
                let archives = archive::prune_archives(conn, now_ms, archive_retention_ms)?;
                Ok(RetentionSweep {
                    events,
                    pairing_codes,
                    idempotency_keys,
                    archives,
                })
            })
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

    /// Claimability of one Task, used for diagnostic reads.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn task_eligibility(&self, task_id: TaskId) -> Result<TaskEligibility, StoreError> {
        self.db
            .call(move |conn| reads::eligibility(conn, &task_id, EligibilityDiagnostics::default()))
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
                reads::claimable_for_worker(conn, worker.inventory.as_ref(), limit)
            })
            .await
    }
}
