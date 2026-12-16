//! Durable Task input delivery: in-memory wakeup over the authoritative SQLite rows
//! (`docs/architecture/task-model.md#task-inputs`).
//!
//! There is no periodic poller and no separate queue manager. A wake is signalled by input
//! submission, Task lifecycle reports, Worker connection establishment, and Hub startup
//! recovery. A drain transaction selects every eligible pending input for one Task and
//! assigns a shared `batch_id` (reusing an already-assigned batch identity after a crash);
//! the batch is delivered as one Worker Control Follow-up request whose `requestId` is the
//! batch ID, so the Worker's existing request dedupe covers retries. Worker replies map to
//! the minimal delivery states: `delivered`, `failed`, `uncertain`, or retain `pending` for
//! temporary Worker-offline / control-busy conditions.

use protocol::{
    AppendDelivery, ControlOperation, ControlOutcome, ControlReason, ExecutorKind,
    TaskControlPayload, TaskId, WorkerId, WorkerWireKind,
};

use crate::state::{now_ms, HubState};
use crate::ws::{encode_hub_frame, new_message_id};

fn reason_label(reason: Option<ControlReason>) -> Option<String> {
    reason.and_then(|reason| {
        serde_json::to_value(reason)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
    })
}

/// Wake one target Task's input delivery on a background task.
pub fn wake(state: &HubState, task_id: TaskId) {
    let state = state.clone();
    tokio::spawn(async move {
        drain_task(&state, task_id).await;
    });
}

/// Wake every Task with pending inputs whose active claim belongs to `worker_id`.
pub fn wake_for_worker(state: &HubState, worker_id: WorkerId) {
    let state = state.clone();
    tokio::spawn(async move {
        let tasks = match state.store.pending_input_tasks_for_worker(worker_id).await {
            Ok(tasks) => tasks,
            Err(error) => {
                tracing::warn!(%error, "could not scan pending Task inputs for Worker");
                return;
            }
        };
        for task_id in tasks {
            drain_task(&state, task_id).await;
        }
    });
}

/// Hub startup recovery: settle delivered rows whose target Round already ended and wake
/// eligible Task runtimes for every pending row. This runs once, not as a periodic poll.
pub fn spawn_recovery(state: &HubState) {
    let state = state.clone();
    tokio::spawn(async move {
        let tasks = match state.store.reconcile_task_inputs(now_ms()).await {
            Ok(tasks) => tasks,
            Err(error) => {
                tracing::warn!(%error, "Task input startup reconciliation failed");
                return;
            }
        };
        for task_id in tasks {
            drain_task(&state, task_id).await;
        }
    });
}

/// Attempt to drain one eligible pending batch for `task_id`.
///
/// The store transaction serializes batch assignment and reuses an already-assigned batch
/// identity, so concurrent drains cannot claim different batches for the same pending rows.
/// Pre-send conditions (Worker offline, control busy, request in flight) leave the rows
/// `pending`; a definitive rejection or unsupported outcome marks the batch `failed`; an
/// ambiguous result marks it `uncertain` and is never replayed automatically.
pub async fn drain_task(state: &HubState, task_id: TaskId) {
    if state.is_shutting_down() {
        return;
    }
    // A claimed Task whose Worker is offline keeps its pending inputs unassigned so they can
    // batch together when the connection returns; nothing was sent, so no batch identity is
    // consumed yet.
    match state
        .store
        .task_input_delivery_target(task_id.clone())
        .await
    {
        Ok(Some(target))
            if matches!(
                target.status,
                protocol::TaskStatus::Running | protocol::TaskStatus::Idle
            ) && !state.is_online(&target.worker_id) =>
        {
            return;
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(%error, task = %task_id, "Task input delivery target could not be read");
            return;
        }
    }
    let timestamp = now_ms();
    let batch = match state
        .store
        .assign_task_input_batch(task_id.clone(), timestamp)
        .await
    {
        Ok(Some(batch)) => batch,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(%error, task = %task_id, "Task input batch could not be assigned");
            return;
        }
    };
    if batch.executor_kind == ExecutorKind::Process {
        if let Ok(events) = state
            .store
            .mark_task_input_batch_failed(
                task_id.clone(),
                batch.batch_id.clone(),
                "notInteractive".to_owned(),
                now_ms(),
            )
            .await
        {
            state.publish_events(events);
        }
        // A failed batch never blocks later pending inputs for the same Task.
        wake(state, task_id);
        return;
    }
    let payload = TaskControlPayload {
        task_id: batch.task_id.clone(),
        request_id: batch.batch_id.clone(),
        operation: ControlOperation::Append,
        message: Some(batch.message.clone()),
        delivery: Some(AppendDelivery::FollowUp),
        after_round: batch.current_round,
    };
    let message_id = new_message_id();
    let Some(frame) = encode_hub_frame(
        WorkerWireKind::TaskControl,
        &batch.worker_id,
        now_ms(),
        &message_id,
        &payload,
    ) else {
        return;
    };
    let waiter = match state.queue_control(&batch.worker_id, &payload, &message_id, frame) {
        Ok(waiter) => waiter,
        // Nothing was sent: temporary Worker-offline or control-busy condition.
        Err(_answer) => return,
    };
    let answer = waiter.wait().await;
    let completed_at = now_ms();
    let events = match answer.outcome {
        ControlOutcome::Accepted => {
            state
                .store
                .mark_task_input_batch_delivered(
                    task_id.clone(),
                    batch.batch_id.clone(),
                    answer.round_number,
                    completed_at,
                )
                .await
        }
        ControlOutcome::Unsupported => {
            let reason = reason_label(answer.reason).unwrap_or_else(|| "notSupported".into());
            state
                .store
                .mark_task_input_batch_failed(
                    task_id.clone(),
                    batch.batch_id.clone(),
                    reason,
                    completed_at,
                )
                .await
        }
        ControlOutcome::Uncertain => {
            let reason =
                reason_label(answer.reason).unwrap_or_else(|| "nativeDeliveryUnknown".into());
            state
                .store
                .mark_task_input_batch_uncertain(
                    task_id.clone(),
                    batch.batch_id.clone(),
                    reason,
                    completed_at,
                )
                .await
        }
        ControlOutcome::Unavailable => {
            // Worker offline, no live execution, or lost control channel: retain pending for
            // the next relevant runtime/lifecycle wakeup.
            return;
        }
        ControlOutcome::Rejected => match answer.reason {
            Some(ControlReason::ControlBusy)
            | Some(ControlReason::RoundMismatch)
            | Some(ControlReason::TaskNotLive)
            | Some(ControlReason::Closing)
            | None => return,
            _ => {
                let reason = reason_label(answer.reason).unwrap_or_else(|| "rejected".into());
                state
                    .store
                    .mark_task_input_batch_failed(
                        task_id.clone(),
                        batch.batch_id.clone(),
                        reason,
                        completed_at,
                    )
                    .await
            }
        },
    };
    if let Ok(events) = events {
        state.publish_events(events);
    }
    // The batch left the pending set (delivered, failed, or uncertain), so any later
    // independent pending inputs may now form the next batch. Temporary conditions
    // returned above deliberately schedule no wake.
    wake(state, task_id);
}
