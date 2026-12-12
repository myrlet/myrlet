//! Async `HubStore` facade for Worker enrollment, inventory, attributes, and reporting.

use std::collections::HashSet;

use protocol::{
    CreateEnrollmentCodeResponse, FinishReceipt, FinishReportRequest, HubEventEnvelope,
    PairWorkerRequest, ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest,
    SecurityTrustSettings, SnapshotWorker, TaskCancelledPayload, TaskId,
    UpdateSecurityTrustRequest, WorkerCredentials, WorkerDetailView, WorkerId, WorkerInventory,
    WorkerMetricsHistoryResponse, WorkerMetricsReportReceipt, WorkerMetricsReportRequest,
    WorkerResultView, WorkerUpdateRequest, WorkerUpdateResponse,
};

use crate::{
    enrollment, execution_state, fleet, inventory, metrics, progress, reports, result, settings,
    AuthenticatedWorker,
};

store_facade! {
    conn,
    // Settings.
    load_settings() -> SecurityTrustSettings { settings::load_settings(conn) }
    update_settings(request: UpdateSecurityTrustRequest, now_ms: i64)
        -> (SecurityTrustSettings, HubEventEnvelope)
    {
        settings::update_settings(conn, &request, now_ms)
    }

    // Fleet administration.
    approve_worker(worker_id: WorkerId, now_ms: i64) -> HubEventEnvelope {
        fleet::approve_worker(conn, &worker_id, now_ms)
    }
    revoke_worker(worker_id: WorkerId, now_ms: i64) -> HubEventEnvelope {
        fleet::revoke_worker(conn, &worker_id, now_ms)
    }
    rotate_worker_credential(worker_id: WorkerId, now_ms: i64)
        -> (WorkerCredentials, HubEventEnvelope)
    {
        fleet::rotate_worker_credential(conn, &worker_id, now_ms)
    }

    // Enrollment and authentication.
    create_enrollment_code(ttl_seconds: Option<u64>, suggested_worker_id: Option<WorkerId>, now_ms: i64)
        -> CreateEnrollmentCodeResponse
    {
        enrollment::create_enrollment_code(conn, ttl_seconds, suggested_worker_id.as_ref(), now_ms)
    }
    redeem_pairing_code(request: PairWorkerRequest, now_ms: i64)
        -> (WorkerCredentials, HubEventEnvelope)
    {
        enrollment::redeem_pairing_code(conn, &request, now_ms)
    }
    authenticate_worker(bearer_token: String) -> AuthenticatedWorker {
        enrollment::authenticate_worker(conn, &bearer_token)
    }
    reauthenticate_worker(bearer_token: String) -> Option<AuthenticatedWorker> {
        enrollment::reauthenticate(conn, &bearer_token)
    }

    // Worker inventory, attributes, and read models.
    record_inventory(worker_id: WorkerId, inventory: WorkerInventory, now_ms: i64)
        -> Option<HubEventEnvelope>
    {
        inventory::record_inventory(conn, &worker_id, &inventory, now_ms)
    }
    touch_worker_seen(worker_id: WorkerId, now_ms: i64) -> () {
        inventory::touch_worker_seen(conn, &worker_id, now_ms)
    }
    validate_execution_states(
        worker_id: WorkerId,
        samples: Vec<protocol::ExecutionStateSample>,
    ) -> Vec<protocol::ExecutionStateSample>
    {
        execution_state::validate_execution_states(conn, &worker_id, samples)
    }
    update_worker_attributes(worker_id: WorkerId, request: WorkerUpdateRequest, now_ms: i64)
        -> (WorkerUpdateResponse, Option<HubEventEnvelope>)
    {
        inventory::update_worker_attributes(conn, &worker_id, &request, now_ms)
    }
    scheduling_workers(online_map: HashSet<WorkerId>) -> Vec<inventory::SchedulingWorker> {
        inventory::scheduling_workers(conn, &online_map)
    }
    list_workers(online_map: HashSet<WorkerId>) -> Vec<SnapshotWorker> {
        inventory::list_workers(conn, &online_map)
    }
    get_worker(worker_id: WorkerId, online_map: HashSet<WorkerId>) -> SnapshotWorker {
        inventory::get_worker(conn, &worker_id, &online_map)
    }
    worker_detail(worker_id: WorkerId, online_map: HashSet<WorkerId>, caller: Option<WorkerId>, claimable_limit: usize)
        -> WorkerDetailView
    {
        inventory::worker_detail_view(conn, &worker_id, &online_map, caller.as_ref(), claimable_limit)
    }

    // Worker resource metric history.
    record_metric_samples(worker_id: WorkerId, request: WorkerMetricsReportRequest, now_ms: i64)
        -> (WorkerMetricsReportReceipt, Option<HubEventEnvelope>)
    {
        metrics::record_samples(conn, &worker_id, &request, now_ms)
    }
    worker_metric_history(worker_id: WorkerId, from_ms: i64, to_ms: i64, after_seq: Option<u64>, limit: usize)
        -> WorkerMetricsHistoryResponse
    {
        metrics::history(conn, &worker_id, from_ms, to_ms, after_seq, limit)
    }

    // Worker reporting.
    record_cancellation_report(worker_id: WorkerId, payload: TaskCancelledPayload, now_ms: i64)
        -> (bool, Option<HubEventEnvelope>)
    {
        reports::record_cancellation_report(conn, &worker_id, &payload, now_ms)
    }
    unacknowledged_cancels(worker_id: WorkerId, retained_task_ids: Vec<TaskId>)
        -> Vec<(TaskId, Option<String>)>
    {
        reports::unacknowledged_cancels(conn, &worker_id, &retained_task_ids)
    }
    record_progress(worker_id: WorkerId, task_id: TaskId, request: ProgressReportRequest, now_ms: i64)
        -> (ProgressReceipt, Option<HubEventEnvelope>)
    {
        progress::record_progress(conn, &worker_id, &task_id, &request, now_ms)
    }
    record_finish(worker_id: WorkerId, task_id: TaskId, request: FinishReportRequest, now_ms: i64)
        -> (FinishReceipt, Vec<HubEventEnvelope>)
    {
        progress::record_finish(conn, &worker_id, &task_id, &request, now_ms)
    }
    record_result(worker_id: WorkerId, task_id: TaskId, request: ResultReportRequest, now_ms: i64)
        -> (ResultReceipt, Option<HubEventEnvelope>)
    {
        result::record_result(conn, &worker_id, &task_id, &request, now_ms)
    }
    worker_result(worker_id: WorkerId, task_id: TaskId) -> WorkerResultView {
        result::worker_result(conn, &worker_id, &task_id)
    }
}

impl crate::HubStore {
    /// Pair a Worker with an explicit credential value (test-support only).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn pair_with_credential(
        &self,
        worker_id: WorkerId,
        token: String,
        now_ms: i64,
    ) -> Result<(), crate::StoreError> {
        self.db
            .call(move |conn| enrollment::pair_with_credential(conn, &worker_id, &token, now_ms))
            .await
    }
}
