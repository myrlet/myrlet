//! Async `HubStore` facade for Task, bundle, claim, read, and event operations.

use std::collections::HashSet;

#[cfg(any(test, feature = "test-support"))]
use myrlet_protocol::EligibilityDiagnostics;
use myrlet_protocol::{
    ActivityPage, ActivityUploadReceipt, ActivityUploadRequest, CancelTaskRequest,
    CapabilityListResponse, ClaimTaskRequest, ClaimTaskResponse, FinishTaskRequest, GlobalSnapshot,
    HubEventEnvelope, PendingTaskUpdate, StatsResponse, TaskBundleImportRequest, TaskCursor,
    TaskDefinition, TaskEligibility, TaskId, TaskListQuery, TaskListResponse, TaskReadResponse,
    TaskRecord, TaskTreeDirection, TaskTreeResponse, WorkerId,
};

use crate::access::CoordinationCredential;
use crate::{
    activity, bundle, capability, claim, commands, events, reads, scoped, BundleOutcome,
    CancellationOutcome, HubStore, StoreError, TaskMutation,
};

/// Rows deleted by one [`HubStore::prune_retained`] sweep.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionSweep {
    pub events: usize,
    pub pairing_codes: usize,
    pub idempotency_keys: usize,
}

impl HubStore {
    pub async fn latest_seq(&self) -> Result<u64, StoreError> {
        self.db.call(|conn| events::latest_seq(conn)).await
    }

    pub async fn list_events_after(
        &self,
        after_seq: u64,
        limit: usize,
        retention_window: usize,
    ) -> Result<Vec<HubEventEnvelope>, StoreError> {
        self.db
            .call(move |conn| events::list_events_after(conn, after_seq, limit, retention_window))
            .await
    }

    /// Trim the event log and expired bookkeeping rows; returns the per-table counts.
    pub async fn prune_retained(
        &self,
        event_window: usize,
        pairing_retention_ms: i64,
        idempotency_retention_ms: i64,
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
                Ok(RetentionSweep {
                    events,
                    pairing_codes,
                    idempotency_keys,
                })
            })
            .await
    }

    pub async fn create_task(
        &self,
        idempotency_key: String,
        task: TaskDefinition,
        owner: Option<CoordinationCredential>,
        now_ms: i64,
    ) -> Result<TaskMutation, StoreError> {
        self.db
            .call(move |conn| {
                commands::create_task(conn, &idempotency_key, &task, owner.as_ref(), now_ms)
            })
            .await
    }

    pub async fn update_task(
        &self,
        idempotency_key: String,
        task_id: TaskId,
        request: PendingTaskUpdate,
        caller: Option<CoordinationCredential>,
        now_ms: i64,
    ) -> Result<TaskMutation, StoreError> {
        self.db
            .call(move |conn| {
                commands::update_task(
                    conn,
                    &idempotency_key,
                    &task_id,
                    &request,
                    caller.as_ref(),
                    now_ms,
                )
            })
            .await
    }

    pub async fn import_bundle(
        &self,
        idempotency_key: String,
        request: TaskBundleImportRequest,
        owner: Option<CoordinationCredential>,
        now_ms: i64,
    ) -> Result<BundleOutcome, StoreError> {
        self.db
            .call(move |conn| {
                bundle::import_bundle(conn, &idempotency_key, &request, owner.as_ref(), now_ms)
            })
            .await
    }

    pub async fn get_task(&self, task_id: TaskId) -> Result<TaskRecord, StoreError> {
        self.db
            .call(move |conn| reads::get_task(conn, &task_id))
            .await
    }

    /// Worker-tier Task detail: the claimed Task in full or a related summary, plus the
    /// one-hop related summaries. `None` means outside the Worker's visibility boundary.
    pub async fn worker_task_read(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
    ) -> Result<Option<TaskReadResponse>, StoreError> {
        self.db
            .call(move |conn| scoped::task_read_for_worker(conn, &worker_id, &task_id))
            .await
    }

    /// Worker-tier Task tree anchored to the Worker's own claimed Task.
    pub async fn worker_task_tree(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
    ) -> Result<Option<TaskTreeResponse>, StoreError> {
        self.db
            .call(move |conn| scoped::task_tree_for_worker(conn, &worker_id, &task_id))
            .await
    }

    /// Worker-tier Activity page for the Worker's own claimed Task.
    pub async fn worker_task_activity(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        after: Option<u64>,
        limit: usize,
    ) -> Result<Option<ActivityPage>, StoreError> {
        self.db
            .call(move |conn| scoped::activity_for_worker(conn, &worker_id, &task_id, after, limit))
            .await
    }

    /// Global Activity page for any Task (Owner/Admin).
    pub async fn task_activity(
        &self,
        task_id: TaskId,
        after: Option<u64>,
        limit: usize,
    ) -> Result<ActivityPage, StoreError> {
        self.db
            .call(move |conn| activity::read_activity(conn, &task_id, after, limit))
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

    /// Worker-tier eligibility for the Worker's own Task or a directly related Task.
    pub async fn worker_task_eligibility(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        online_map: HashSet<WorkerId>,
        now_ms: i64,
    ) -> Result<Option<TaskEligibility>, StoreError> {
        self.db
            .call(move |conn| {
                scoped::eligibility_for_worker(conn, &worker_id, &task_id, &online_map, now_ms)
            })
            .await
    }

    /// Filtered, keyset-paginated Task summaries for `GET /v1/tasks`.
    pub async fn list_tasks(&self, query: TaskListQuery) -> Result<TaskListResponse, StoreError> {
        self.db
            .call(move |conn| reads::list_tasks(conn, &query))
            .await
    }

    /// Read-only Hub operations overview for `GET /v1/stats`.
    pub async fn stats(
        &self,
        online_map: HashSet<WorkerId>,
        now_ms: i64,
    ) -> Result<StatsResponse, StoreError> {
        self.db
            .call(move |conn| crate::stats::stats(conn, &online_map, now_ms))
            .await
    }

    pub async fn get_task_tree(
        &self,
        task_id: TaskId,
        direction: TaskTreeDirection,
        max_depth: u8,
        limit: usize,
    ) -> Result<TaskTreeResponse, StoreError> {
        self.db
            .call(move |conn| reads::get_task_tree(conn, &task_id, direction, max_depth, limit))
            .await
    }

    pub async fn list_snapshot(
        &self,
        online_map: HashSet<WorkerId>,
        max_tasks: usize,
        now_ms: i64,
    ) -> Result<GlobalSnapshot, StoreError> {
        self.db
            .call(move |conn| reads::list_snapshot(conn, &online_map, max_tasks, now_ms))
            .await
    }

    pub async fn cancel_task(
        &self,
        idempotency_key: String,
        task_id: TaskId,
        request: CancelTaskRequest,
        caller: Option<CoordinationCredential>,
        now_ms: i64,
    ) -> Result<CancellationOutcome, StoreError> {
        self.db
            .call(move |conn| {
                commands::cancel_task(
                    conn,
                    &idempotency_key,
                    &task_id,
                    &request,
                    caller.as_ref(),
                    now_ms,
                )
            })
            .await
    }

    pub async fn finish_coordination_task(
        &self,
        idempotency_key: String,
        task_id: TaskId,
        request: FinishTaskRequest,
        caller: Option<CoordinationCredential>,
        now_ms: i64,
    ) -> Result<TaskMutation, StoreError> {
        self.db
            .call(move |conn| {
                commands::finish_coordination_task(
                    conn,
                    &idempotency_key,
                    &task_id,
                    &request,
                    caller.as_ref(),
                    now_ms,
                )
            })
            .await
    }

    pub async fn take_ownership(
        &self,
        idempotency_key: String,
        task_id: TaskId,
        caller: Option<CoordinationCredential>,
        now_ms: i64,
    ) -> Result<TaskMutation, StoreError> {
        self.db
            .call(move |conn| {
                commands::take_ownership(conn, &idempotency_key, &task_id, caller.as_ref(), now_ms)
            })
            .await
    }

    pub async fn claim_task(
        &self,
        worker_id: WorkerId,
        request: ClaimTaskRequest,
        now_ms: i64,
    ) -> Result<(ClaimTaskResponse, Option<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| claim::claim_task(conn, &worker_id, &request, now_ms))
            .await
    }

    pub async fn record_activity(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        request: ActivityUploadRequest,
        now_ms: i64,
    ) -> Result<(ActivityUploadReceipt, Option<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| {
                activity::record_activity(conn, &worker_id, &task_id, &request, now_ms)
            })
            .await
    }

    /// Claimability of one Task, used for diagnostic reads.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn task_eligibility(&self, task_id: TaskId) -> Result<TaskEligibility, StoreError> {
        self.db
            .call(move |conn| reads::eligibility(conn, &task_id, EligibilityDiagnostics::default()))
            .await
    }

    /// Claimability of one Task with read-only diagnostics over the live fleet.
    pub async fn task_eligibility_diagnostics(
        &self,
        task_id: TaskId,
        online_map: HashSet<WorkerId>,
        now_ms: i64,
    ) -> Result<TaskEligibility, StoreError> {
        self.db
            .call(move |conn| crate::eligibility::diagnose(conn, &task_id, &online_map, now_ms))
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

    pub async fn list_queued_tasks(
        &self,
        after: Option<TaskCursor>,
        limit: usize,
    ) -> Result<reads::QueuedPage, StoreError> {
        self.db
            .call(move |conn| reads::list_queued_tasks(conn, after.as_ref(), limit))
            .await
    }

    pub async fn list_capabilities(&self) -> Result<CapabilityListResponse, StoreError> {
        self.db
            .call(|conn| capability::list_capabilities(conn))
            .await
    }

    pub async fn add_capability(
        &self,
        request: myrlet_protocol::CreateCapabilityRequest,
        now_ms: i64,
    ) -> Result<(myrlet_protocol::CreateCapabilityResponse, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| capability::add_capability(conn, &request, now_ms))
            .await
    }

    pub async fn remove_capability(
        &self,
        name: String,
        now_ms: i64,
    ) -> Result<(myrlet_protocol::RemoveCapabilityResponse, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| capability::remove_capability(conn, &name, now_ms))
            .await
    }
}
