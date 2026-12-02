//! Worker WSS frame envelope and typed payloads for the closed V1 9-kind matrix
//! (`worker-protocol.md#minimal-wss-frame-matrix`).
//!
//! There is no connection epoch and no resync frame: the Hub keeps one in-memory current
//! connection per Worker and hands it an opaque `connectionId` in `hub.welcome`.

/// Maximum silence before the Worker or Hub retries the WSS connection.
pub const LEASE_TTL_MS: u64 = 15_000;

use serde::{Deserialize, Serialize};

use crate::id::{SlotId, TaskId, WorkerId};
use crate::inventory::WorkerInventory;
use crate::task::CancelState;

/// Maximum accepted WSS frame size (512 KiB).
pub const MAX_WS_FRAME_BYTES: usize = 512 * 1024;

/// Header carrying the current connection token on every Worker HTTP write.
pub const CONNECTION_ID_HEADER: &str = "Myrlet-Connection-Id";

/// Closed set of the 9 V1 Worker WSS frame kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkerWireKind {
    #[serde(rename = "worker.hello")]
    WorkerHello,
    #[serde(rename = "hub.welcome")]
    HubWelcome,
    #[serde(rename = "worker.heartbeat")]
    WorkerHeartbeat,
    #[serde(rename = "hub.heartbeat_ack")]
    HubHeartbeatAck,
    #[serde(rename = "hub.wakeup")]
    HubWakeup,
    #[serde(rename = "task.cancel")]
    TaskCancel,
    #[serde(rename = "task.cancelled")]
    TaskCancelled,
    #[serde(rename = "task.cancelled_ack")]
    TaskCancelledAck,
    #[serde(rename = "worker.bye")]
    WorkerBye,
}

/// Common WSS frame envelope wrapping one typed payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerWireEnvelope<T = serde_json::Value> {
    pub v: String,
    pub kind: WorkerWireKind,
    pub message_id: String,
    pub worker_id: WorkerId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_id: Option<SlotId>,
    pub sent_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    pub payload: T,
}

/// `worker.hello`: present the reported inventory and the locally retained non-terminal
/// Task IDs, so the Hub can replay unacknowledged `task.cancel` frames.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerHelloPayload {
    pub inventory: WorkerInventory,
    #[serde(default)]
    pub retained_task_ids: Vec<TaskId>,
}

/// `hub.welcome`: the Hub identity, the in-memory `connectionId`, and the fixed timings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubWelcomePayload {
    pub hub_id: String,
    pub worker_id: WorkerId,
    pub connection_id: String,
    pub heartbeat_interval_ms: u64,
    pub lease_ttl_ms: u64,
}

/// `worker.heartbeat`: connection liveness only; it never resends inventory or Task IDs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerHeartbeatPayload {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubHeartbeatAckPayload {
    pub server_time_ms: i64,
}

/// `hub.wakeup`: one queued Task this Worker may claim. The hint reserves nothing and
/// creates no claim; claiming is a separate, explicit Worker decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubWakeupPayload {
    pub task_id: TaskId,
}

/// `task.cancel`: the Hub requests cancellation of one Task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCancelPayload {
    pub task_id: TaskId,
    pub reason: Option<String>,
}

/// `task.cancelled`: the Worker relays the Harness cancellation response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCancelledPayload {
    pub task_id: TaskId,
    pub state: CancelState,
    pub reason: Option<String>,
}

/// `task.cancelled_ack`: idempotent Hub acknowledgement keyed by `taskId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCancelledAckPayload {
    pub task_id: TaskId,
    pub recorded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerByePayload {
    pub reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::ExecutorKind;

    const KINDS: [(WorkerWireKind, &str); 9] = [
        (WorkerWireKind::WorkerHello, "worker.hello"),
        (WorkerWireKind::HubWelcome, "hub.welcome"),
        (WorkerWireKind::WorkerHeartbeat, "worker.heartbeat"),
        (WorkerWireKind::HubHeartbeatAck, "hub.heartbeat_ack"),
        (WorkerWireKind::HubWakeup, "hub.wakeup"),
        (WorkerWireKind::TaskCancel, "task.cancel"),
        (WorkerWireKind::TaskCancelled, "task.cancelled"),
        (WorkerWireKind::TaskCancelledAck, "task.cancelled_ack"),
        (WorkerWireKind::WorkerBye, "worker.bye"),
    ];

    #[test]
    fn kind_set_is_exactly_the_nine_closed_wire_names() {
        for (kind, wire) in KINDS {
            assert_eq!(serde_json::to_value(kind).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<WorkerWireKind>(serde_json::json!(wire)).unwrap(),
                kind
            );
        }
        for closed in [
            "worker.inventory",
            "worker.inventory_ack",
            "worker.resync",
            "task.offer",
            "task.finished",
            "hub.cancel",
        ] {
            assert!(serde_json::from_str::<WorkerWireKind>(&format!("\"{closed}\"")).is_err());
        }
    }

    fn envelope<T>(kind: WorkerWireKind, payload: T) -> WorkerWireEnvelope<T> {
        WorkerWireEnvelope {
            v: crate::WORKER_PROTOCOL_VERSION.to_string(),
            kind,
            message_id: "msg_1".into(),
            worker_id: WorkerId::new("wkr_000000000000"),
            slot_id: None,
            sent_at_ms: 1_764_070_000_000,
            reply_to: None,
            payload,
        }
    }

    #[test]
    fn envelope_is_camel_case_without_an_epoch_and_rejects_one() {
        let value = serde_json::to_value(envelope(
            WorkerWireKind::WorkerBye,
            WorkerByePayload { reason: None },
        ))
        .unwrap();
        assert_eq!(value["v"], crate::WORKER_PROTOCOL_VERSION);
        assert_eq!(value["messageId"], "msg_1");
        assert_eq!(value["sentAtMs"], 1_764_070_000_000_i64);
        assert!(value.get("slotId").is_none());
        assert!(value.get("connectionEpoch").is_none());
        assert!(value.get("connectionId").is_none());
        let mut with_epoch = value.clone();
        with_epoch["connectionEpoch"] = serde_json::json!(2);
        assert!(serde_json::from_value::<WorkerWireEnvelope>(with_epoch).is_err());
    }

    #[test]
    fn welcome_carries_hub_worker_connection_and_timings() {
        let welcome = HubWelcomePayload {
            hub_id: "hub_1".into(),
            worker_id: WorkerId::new("wkr_000000000000"),
            connection_id: "conn_1".into(),
            heartbeat_interval_ms: 5_000,
            lease_ttl_ms: 15_000,
        };
        let value = serde_json::to_value(&welcome).unwrap();
        assert_eq!(value["connectionId"], "conn_1");
        assert_eq!(value["heartbeatIntervalMs"], 5_000);
        assert_eq!(value["leaseTtlMs"], 15_000);
        assert!(value.get("connectionEpoch").is_none());
        assert_eq!(
            serde_json::from_value::<HubWelcomePayload>(value).unwrap(),
            welcome
        );
    }

    #[test]
    fn hello_carries_inventory_and_retained_task_ids() {
        let hello = WorkerHelloPayload {
            inventory: WorkerInventory {
                slots: 2,
                capabilities: vec!["docker".into()],
                executor_kinds: vec![ExecutorKind::Claude],
            },
            retained_task_ids: vec![TaskId::new("task_1")],
        };
        let value = serde_json::to_value(&hello).unwrap();
        assert_eq!(value["inventory"]["slots"], 2);
        assert_eq!(value["retainedTaskIds"][0], "task_1");
        assert!(value.get("activeDeliveryIds").is_none());
        assert_eq!(
            serde_json::from_value::<WorkerHelloPayload>(value).unwrap(),
            hello
        );
    }

    #[test]
    fn wakeup_reserves_nothing_and_names_only_a_task() {
        let wakeup: HubWakeupPayload = serde_json::from_str(r#"{"taskId":"task_1"}"#).unwrap();
        assert_eq!(wakeup.task_id.as_str(), "task_1");
        assert!(serde_json::from_str::<HubWakeupPayload>(
            r#"{"taskId":"task_1","eligibleSlotIds":["slot-1"]}"#
        )
        .is_err());
    }

    #[test]
    fn heartbeat_is_an_empty_liveness_payload() {
        let heartbeat: WorkerHeartbeatPayload = serde_json::from_str("{}").unwrap();
        assert_eq!(heartbeat, WorkerHeartbeatPayload {});
        // A heartbeat never resends the full inventory or retained Task IDs.
        assert!(
            serde_json::from_str::<WorkerHeartbeatPayload>(r#"{"activeDeliveryIds":["d"]}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<WorkerHeartbeatPayload>(r#"{"retainedTaskIds":["t"]}"#).is_err()
        );
    }

    #[test]
    fn cancel_payloads_are_keyed_by_task_id() {
        let cancel = TaskCancelPayload {
            task_id: TaskId::new("task_1"),
            reason: Some("operator".into()),
        };
        let value = serde_json::to_value(&cancel).unwrap();
        assert_eq!(value["taskId"], "task_1");
        assert!(value.get("deliveryId").is_none());
        let ack = TaskCancelledAckPayload {
            task_id: TaskId::new("task_1"),
            recorded: true,
        };
        assert_eq!(
            serde_json::to_value(&ack).unwrap(),
            serde_json::json!({ "taskId": "task_1", "recorded": true })
        );
        assert!(serde_json::from_str::<TaskCancelledPayload>(
            r#"{"taskId":"t","deliveryId":"d","state":"confirmed","reason":null}"#
        )
        .is_err());
    }

    #[test]
    fn connection_id_header_constant_is_the_contract_name() {
        assert_eq!(CONNECTION_ID_HEADER, "Myrlet-Connection-Id");
    }
}
