//! Async `HubStore` facade for Worker enrollment, inventory, attributes, and reporting.

use std::collections::HashSet;

use myrlet_protocol::{
    CreateEnrollmentCodeResponse, FinishReceipt, FinishReportRequest, HubEventEnvelope,
    PairWorkerRequest, ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest,
    SecurityTrustSettings, SnapshotWorker, TaskCancelledPayload, TaskId,
    UpdateSecurityTrustRequest, WorkerCredentials, WorkerDetailView, WorkerId, WorkerInventory,
    WorkerResultView, WorkerUpdateRequest, WorkerUpdateResponse,
};

use crate::{
    enrollment, fleet, inventory, progress, reports, result, settings, HubStore, StoreError,
};

impl HubStore {
    /// The Hub installation ID stored in the singleton `hub_settings` row.
    pub async fn hub_id(&self) -> Result<String, StoreError> {
        self.db.call(|conn| settings::load_hub_id(conn)).await
    }

    /// The Hub-wide Security & Trust policy.
    pub async fn load_settings(&self) -> Result<SecurityTrustSettings, StoreError> {
        self.db.call(|conn| settings::load_settings(conn)).await
    }

    /// Merge a policy patch and return the stored value.
    pub async fn update_settings(
        &self,
        request: UpdateSecurityTrustRequest,
        now_ms: i64,
    ) -> Result<(SecurityTrustSettings, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| settings::update_settings(conn, &request, now_ms))
            .await
    }

    /// Approve a pending Worker; repeating approval is harmless.
    pub async fn approve_worker(
        &self,
        worker_id: WorkerId,
        now_ms: i64,
    ) -> Result<HubEventEnvelope, StoreError> {
        self.db
            .call(move |conn| fleet::approve_worker(conn, &worker_id, now_ms))
            .await
    }

    pub async fn record_cancellation_report(
        &self,
        worker_id: WorkerId,
        payload: TaskCancelledPayload,
        now_ms: i64,
    ) -> Result<(bool, Option<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| {
                reports::record_cancellation_report(conn, &worker_id, &payload, now_ms)
            })
            .await
    }

    /// Cancelled Tasks this Worker claimed whose cancellation it has not acknowledged.
    pub async fn unacknowledged_cancels(
        &self,
        worker_id: WorkerId,
        retained_task_ids: Vec<TaskId>,
    ) -> Result<Vec<(TaskId, Option<String>)>, StoreError> {
        self.db
            .call(move |conn| reports::unacknowledged_cancels(conn, &worker_id, &retained_task_ids))
            .await
    }

    pub async fn record_progress(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        request: ProgressReportRequest,
        now_ms: i64,
    ) -> Result<(ProgressReceipt, Option<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| {
                progress::record_progress(conn, &worker_id, &task_id, &request, now_ms)
            })
            .await
    }

    pub async fn record_finish(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        request: FinishReportRequest,
        now_ms: i64,
    ) -> Result<(FinishReceipt, Vec<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| progress::record_finish(conn, &worker_id, &task_id, &request, now_ms))
            .await
    }

    pub async fn record_result(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
        request: ResultReportRequest,
        now_ms: i64,
    ) -> Result<(ResultReceipt, Option<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| result::record_result(conn, &worker_id, &task_id, &request, now_ms))
            .await
    }

    pub async fn create_enrollment_code(
        &self,
        ttl_seconds: Option<u64>,
        suggested_worker_id: Option<WorkerId>,
        now_ms: i64,
    ) -> Result<CreateEnrollmentCodeResponse, StoreError> {
        self.db
            .call(move |conn| {
                enrollment::create_enrollment_code(
                    conn,
                    ttl_seconds,
                    suggested_worker_id.as_ref(),
                    now_ms,
                )
            })
            .await
    }

    pub async fn redeem_pairing_code(
        &self,
        hub_id: String,
        request: PairWorkerRequest,
        now_ms: i64,
    ) -> Result<(WorkerCredentials, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| enrollment::redeem_pairing_code(conn, &hub_id, &request, now_ms))
            .await
    }

    pub async fn authenticate_worker(
        &self,
        bearer_token: String,
    ) -> Result<enrollment::AuthenticatedWorker, StoreError> {
        self.db
            .call(move |conn| enrollment::authenticate_worker(conn, &bearer_token))
            .await
    }

    pub async fn rotate_worker_credential(
        &self,
        hub_id: String,
        worker_id: WorkerId,
        now_ms: i64,
    ) -> Result<(WorkerCredentials, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| fleet::rotate_worker_credential(conn, &hub_id, &worker_id, now_ms))
            .await
    }

    pub async fn revoke_worker(
        &self,
        worker_id: WorkerId,
        now_ms: i64,
    ) -> Result<HubEventEnvelope, StoreError> {
        self.db
            .call(move |conn| fleet::revoke_worker(conn, &worker_id, now_ms))
            .await
    }

    /// Store the inventory a `worker.hello` reported as its latest one.
    pub async fn record_inventory(
        &self,
        worker_id: WorkerId,
        inventory: WorkerInventory,
        now_ms: i64,
    ) -> Result<Option<HubEventEnvelope>, StoreError> {
        self.db
            .call(move |conn| inventory::record_inventory(conn, &worker_id, &inventory, now_ms))
            .await
    }

    pub async fn touch_worker_seen(
        &self,
        worker_id: WorkerId,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db
            .call(move |conn| inventory::touch_worker_seen(conn, &worker_id, now_ms))
            .await
    }

    /// Apply the present Admin-set attributes and return the stored values.
    pub async fn update_worker_attributes(
        &self,
        worker_id: WorkerId,
        request: WorkerUpdateRequest,
        now_ms: i64,
    ) -> Result<(WorkerUpdateResponse, Option<HubEventEnvelope>), StoreError> {
        self.db
            .call(move |conn| {
                inventory::update_worker_attributes(conn, &worker_id, &request, now_ms)
            })
            .await
    }

    pub async fn list_workers(
        &self,
        online_map: HashSet<WorkerId>,
    ) -> Result<Vec<SnapshotWorker>, StoreError> {
        self.db
            .call(move |conn| inventory::list_workers(conn, &online_map))
            .await
    }

    /// Pair a Worker with an explicit credential value (test-support only).
    #[cfg(any(test, feature = "test-support"))]
    pub async fn pair_with_credential(
        &self,
        worker_id: WorkerId,
        token: String,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        self.db
            .call(move |conn| enrollment::pair_with_credential(conn, &worker_id, &token, now_ms))
            .await
    }

    /// Revalidate a stream's original Worker credential and its current tier.
    pub async fn reauthenticate_worker(
        &self,
        bearer_token: String,
    ) -> Result<Option<enrollment::AuthenticatedWorker>, StoreError> {
        self.db
            .call(move |conn| enrollment::reauthenticate(conn, &bearer_token))
            .await
    }

    /// The Global-Snapshot projection of one Worker.
    pub async fn get_worker(
        &self,
        worker_id: WorkerId,
        online_map: HashSet<WorkerId>,
    ) -> Result<SnapshotWorker, StoreError> {
        self.db
            .call(move |conn| inventory::get_worker(conn, &worker_id, &online_map))
            .await
    }

    /// One Worker's detail; `caller` is `None` for Admin and `Some` for a Worker principal.
    pub async fn worker_detail(
        &self,
        worker_id: WorkerId,
        online_map: HashSet<WorkerId>,
        caller: Option<WorkerId>,
        claimable_limit: usize,
    ) -> Result<WorkerDetailView, StoreError> {
        self.db
            .call(move |conn| {
                inventory::worker_detail_view(
                    conn,
                    &worker_id,
                    &online_map,
                    caller.as_ref(),
                    claimable_limit,
                )
            })
            .await
    }

    /// One Task's current Hub result, after verifying Worker ownership.
    pub async fn worker_result(
        &self,
        worker_id: WorkerId,
        task_id: TaskId,
    ) -> Result<WorkerResultView, StoreError> {
        self.db
            .call(move |conn| result::worker_result(conn, &worker_id, &task_id))
            .await
    }
}
