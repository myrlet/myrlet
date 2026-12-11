//! Canonical Hub frames for driving a Worker over the stub WSS connection.

use serde_json::{json, Value};

use protocol::WORKER_PROTOCOL_VERSION;

use crate::support::{CONNECTION_ID, WORKER_ID};

/// One Hub control frame with the canonical envelope (no epoch, no connection id).
pub fn hub_frame(kind: &str, payload: Value) -> Value {
    json!({
        "v": WORKER_PROTOCOL_VERSION,
        "kind": kind,
        "messageId": format!("msg_{}", uuid::Uuid::new_v4().simple()),
        "workerId": WORKER_ID,
        "sentAtMs": 1,
        "payload": payload,
    })
}

/// `hub.welcome` carrying the stub's `connectionId` and timings.
pub fn welcome_frame() -> Value {
    welcome_frame_with(CONNECTION_ID, 5_000, 20_000)
}

/// `hub.welcome` with an explicit connection token and timings.
pub fn welcome_frame_with(
    connection_id: &str,
    heartbeat_interval_ms: u64,
    lease_ttl_ms: u64,
) -> Value {
    hub_frame(
        "hub.welcome",
        json!({
            "workerId": WORKER_ID,
            "connectionId": connection_id,
            "heartbeatIntervalMs": heartbeat_interval_ms,
            "leaseTtlMs": lease_ttl_ms,
        }),
    )
}

/// `task.cancelled_ack` for one Task.
pub fn cancelled_ack(task_id: &str, recorded: bool) -> Value {
    hub_frame(
        "task.cancelled_ack",
        json!({ "taskId": task_id, "recorded": recorded }),
    )
}

/// `hub.wakeup`: one queued Task the Worker may claim.
pub fn wakeup_frame(task_id: &str) -> Value {
    hub_frame("hub.wakeup", json!({ "taskId": task_id }))
}
