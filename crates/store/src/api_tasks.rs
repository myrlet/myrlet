//! Async `HubStore` facade for Task, bundle, claim, read, and event operations.
//!
//! The `store_facade!` table below stays in this module so the whole generated async surface
//! is visible in one place. Hand-written multi-step operations live in cohesive submodules:
//! `archive` publishes and opens verified archives, `artifact` downloads confirmed Artifacts
//! and recovers interrupted publications, `retention` runs the prune sweeps, `claimable`
//! serves scheduling hints, and `test_support` holds query-plan gates.

use std::collections::{HashMap, HashSet};

use protocol::{
    ActivityPage, ActivityUploadReceipt, ActivityUploadRequest, CancelTaskRequest,
    CapabilityListResponse, ClaimNextRequest, ClaimTaskRequest, ClaimTaskResponse, GlobalSnapshot,
    HubEventEnvelope, LifecycleReceipt, LifecycleReport, LinkRegistrationReceipt,
    LinkRegistrationRequest, PendingTaskUpdate, RoundDetail, RoundPage, RoundResultReceipt,
    RoundResultReport, StatsResponse, TaskBundleImportRequest, TaskDefinition, TaskEligibility,
    TaskId, TaskListQuery, TaskListResponse, TaskReadResponse, TaskRecord, TaskTreeDirection,
    TaskTreeResponse, TriggerTaskRequest, UsageStatsQuery, UsageStatsResponse, WorkerId,
    WorkerMetricSampleRecord,
};

use crate::access::Coordinator;
use crate::{
    activity, bundle, capability, claim, commands, deliverable, reads, scoped, BundleOutcome,
    CancellationOutcome, TaskMutation, TriggerOutcome,
};

mod archive;
mod artifact;
mod claimable;
mod retention;
#[cfg(any(test, feature = "test-support"))]
mod test_support;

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
    failed_task_watermark() -> Option<reads::FailedTaskCursor> {
        reads::failed_task_watermark(conn)
    }
    failed_tasks_after(after: Option<reads::FailedTaskCursor>, limit: usize)
        -> Vec<reads::FailedTaskCursor>
    {
        reads::failed_tasks_after(conn, after.as_ref(), limit)
    }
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
    worker_task_rounds_since(
        worker_id: WorkerId,
        task_id: TaskId,
        after: Option<u32>,
        limit: usize,
        since_ms: Option<i64>,
    ) -> Option<RoundPage>
    {
        scoped::rounds_since_for_worker(conn, &worker_id, &task_id, after, limit, since_ms)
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
    task_rounds_since(
        task_id: TaskId,
        after: Option<u32>,
        limit: usize,
        since_ms: Option<i64>,
    ) -> RoundPage {
        crate::rounds::read_rounds_since(conn, &task_id, after, limit, since_ms)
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
        claim::claim_next(conn, &worker_id, &request, now_ms, |_, _, _| {})
    }
    claim_next_with_refusals(
        worker_id: WorkerId,
        request: ClaimNextRequest,
        now_ms: i64,
        on_refusal: impl FnMut(&TaskId, usize, usize) + Send + 'static,
    ) -> Option<(ClaimTaskResponse, Option<HubEventEnvelope>)> {
        claim::claim_next(conn, &worker_id, &request, now_ms, on_refusal)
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
