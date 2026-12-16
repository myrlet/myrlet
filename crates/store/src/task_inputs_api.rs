//! Async `HubStore` facade for durable Task inputs.

use protocol::{
    HubEventEnvelope, SubmitTaskInputRequest, TaskId, TaskInputListResponse, TaskInputResolution,
    TaskInputStatus, TaskInputView,
};

use crate::access::Coordinator;
use crate::task_inputs::{self, InputBatch, InputDeliveryTarget, SubmitInputOutcome};

store_facade! {
    conn,
    submit_task_input(
        task_id: TaskId,
        request: SubmitTaskInputRequest,
        caller: Coordinator,
        now_ms: i64,
    ) -> SubmitInputOutcome {
        task_inputs::submit_input(conn, &task_id, &request, &caller, now_ms)
    }
    list_task_inputs(
        task_id: TaskId,
        caller: Coordinator,
        status: Option<TaskInputStatus>,
    ) -> TaskInputListResponse {
        task_inputs::list_inputs(conn, &task_id, &caller, status)
    }
    read_task_input(task_id: TaskId, input_id: String) -> Option<TaskInputView> {
        task_inputs::read_input(conn, &task_id, &input_id)
    }
    task_input_delivery_target(task_id: TaskId) -> Option<InputDeliveryTarget> {
        task_inputs::input_delivery_target(conn, &task_id)
    }
    assign_task_input_batch(task_id: TaskId, now_ms: i64) -> Option<InputBatch> {
        task_inputs::assign_batch(conn, &task_id, now_ms)
    }
    mark_task_input_batch_delivered(
        task_id: TaskId,
        batch_id: String,
        target_round_number: Option<u32>,
        now_ms: i64,
    ) -> Vec<HubEventEnvelope> {
        task_inputs::mark_batch_delivered(conn, &task_id, &batch_id, target_round_number, now_ms)
    }
    mark_task_input_batch_failed(
        task_id: TaskId,
        batch_id: String,
        reason: String,
        now_ms: i64,
    ) -> Vec<HubEventEnvelope> {
        task_inputs::mark_batch_failed(conn, &task_id, &batch_id, &reason, now_ms)
    }
    mark_task_input_batch_uncertain(
        task_id: TaskId,
        batch_id: String,
        reason: String,
        now_ms: i64,
    ) -> Vec<HubEventEnvelope> {
        task_inputs::mark_batch_uncertain(conn, &task_id, &batch_id, &reason, now_ms)
    }
    resolve_task_input_batch(
        task_id: TaskId,
        batch_id: String,
        resolution: TaskInputResolution,
        caller: Coordinator,
        now_ms: i64,
    ) -> (Vec<TaskInputView>, Vec<HubEventEnvelope>) {
        task_inputs::resolve_batch(conn, &task_id, &batch_id, resolution, &caller, now_ms)
    }
    pending_input_tasks_for_worker(worker_id: protocol::WorkerId) -> Vec<TaskId> {
        task_inputs::pending_tasks_for_worker(conn, &worker_id)
    }
    reconcile_task_inputs(now_ms: i64) -> Vec<TaskId> {
        task_inputs::reconcile_inputs(conn, now_ms)
    }
}
