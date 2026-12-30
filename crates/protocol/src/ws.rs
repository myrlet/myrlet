//! Worker WSS frame envelope and typed payloads for the closed 11-kind matrix
//! (`worker-protocol.md#minimal-wss-frame-matrix`).
//!
//! The Hub keeps one in-memory current connection per Worker and hands it an opaque
//! `connectionId` in `hub.welcome`.

/// Maximum silence before the Worker or Hub retries the WSS connection.
pub const LEASE_TTL_MS: u64 = 15_000;

use serde::{Deserialize, Serialize};

use crate::id::{SlotId, TaskId, WorkerId, MAX_SLOTS};
use crate::inventory::WorkerInventory;
use crate::task::CancelState;
/// Maximum accepted WSS frame size (512 KiB).
pub const MAX_WS_FRAME_BYTES: usize = 512 * 1024;
/// Maximum `retainedTaskIds` entries accepted in one `worker.hello`, matching the Slot bound.
pub const MAX_RETAINED_TASK_IDS: usize = MAX_SLOTS as usize;

/// Header carrying the current connection token on every Worker HTTP write.
pub const CONNECTION_ID_HEADER: &str = "Myrlet-Connection-Id";

/// Closed set of the 11 Worker WSS frame kinds: the nine base kinds plus the live
/// control request/reply pair (`task.control`, `task.control_result`).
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
    #[serde(rename = "task.control")]
    TaskControl,
    #[serde(rename = "task.control_result")]
    TaskControlResult,
}

/// Common WSS frame envelope wrapping one typed payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerWireEnvelope<T = serde_json::Value> {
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
    /// Locally retained non-terminal Task IDs, capped by [`MAX_RETAINED_TASK_IDS`]
    /// before the Hub deduplicates them for cancellation replay.
    #[serde(default)]
    pub retained_task_ids: Vec<TaskId>,
}

/// `hub.welcome`: the in-memory `connectionId` and the fixed timings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubWelcomePayload {
    pub worker_id: WorkerId,
    pub connection_id: String,
    pub heartbeat_interval_ms: u64,
    pub lease_ttl_ms: u64,
}

/// `worker.heartbeat`: connection liveness, the current freshness of the Worker's live
/// interactive executions, optionally its latest resource-metric sample, and optionally
/// a latest-only inventory refresh after a successful `worker.yaml` hot-reload. It does not
/// periodically resend inventory, Task IDs, or a lifecycle state.
///
/// `liveTaskIds` is freshness data only: the Task IDs for which this connection currently
/// proves a usable live interactive control channel with no active turn or pending work. It
/// carries no business state and is not a lifecycle transition; the Hub derives an
/// actionable `idle` from the last committed lifecycle plus this freshness, never from a
/// heartbeat.
///
/// `inventory` is present only when a running Worker reloaded a changed inventory without
/// reconnecting; the Hub replaces the latest inventory under the current-connection fence.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerHeartbeatPayload {
    /// Task IDs with a usable live interactive execution on this connection; omitted
    /// entirely when the Worker holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_task_ids: Vec<TaskId>,
    /// The latest resource-metric sample observed since the previous heartbeat, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<crate::metrics::WorkerMetricSample>,
    /// Updated inventory after a hot-reload; omitted on ordinary heartbeats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inventory: Option<WorkerInventory>,
}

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
    use crate::inventory::{ExecutorInventory, ExecutorKind};

    const KINDS: [(WorkerWireKind, &str); 11] = [
        (WorkerWireKind::WorkerHello, "worker.hello"),
        (WorkerWireKind::HubWelcome, "hub.welcome"),
        (WorkerWireKind::WorkerHeartbeat, "worker.heartbeat"),
        (WorkerWireKind::HubHeartbeatAck, "hub.heartbeat_ack"),
        (WorkerWireKind::HubWakeup, "hub.wakeup"),
        (WorkerWireKind::TaskCancel, "task.cancel"),
        (WorkerWireKind::TaskCancelled, "task.cancelled"),
        (WorkerWireKind::TaskCancelledAck, "task.cancelled_ack"),
        (WorkerWireKind::WorkerBye, "worker.bye"),
        (WorkerWireKind::TaskControl, "task.control"),
        (WorkerWireKind::TaskControlResult, "task.control_result"),
    ];

    #[test]
    fn kind_set_is_exactly_the_eleven_closed_wire_names() {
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
            "task.pause",
            "task.input",
        ] {
            assert!(serde_json::from_str::<WorkerWireKind>(&format!("\"{closed}\"")).is_err());
        }
    }

    fn envelope<T>(kind: WorkerWireKind, payload: T) -> WorkerWireEnvelope<T> {
        WorkerWireEnvelope {
            kind,
            message_id: "msg_1".into(),
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            slot_id: None,
            sent_at_ms: 1_764_070_000_000,
            reply_to: None,
            payload,
        }
    }

    #[test]
    fn envelope_is_camel_case_and_rejects_unknown_fields() {
        let value = serde_json::to_value(envelope(
            WorkerWireKind::WorkerBye,
            WorkerByePayload { reason: None },
        ))
        .unwrap();
        assert_eq!(value["messageId"], "msg_1");
        assert!(
            value.get("v").is_none(),
            "the envelope carries no protocol version field"
        );
        assert_eq!(value["sentAtMs"], 1_764_070_000_000_i64);
        assert!(value.get("slotId").is_none());
        assert!(value.get("connectionId").is_none());
        let mut unknown = value.clone();
        unknown["unknownField"] = serde_json::json!(2);
        assert!(serde_json::from_value::<WorkerWireEnvelope>(unknown).is_err());
    }

    #[test]
    fn welcome_carries_worker_connection_and_timings() {
        let welcome = HubWelcomePayload {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            connection_id: "conn_1".into(),
            heartbeat_interval_ms: 5_000,
            lease_ttl_ms: 15_000,
        };
        let value = serde_json::to_value(&welcome).unwrap();
        assert_eq!(value["connectionId"], "conn_1");
        assert_eq!(value["heartbeatIntervalMs"], 5_000);
        assert_eq!(value["leaseTtlMs"], 15_000);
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
                executors: vec![ExecutorKind::Claude.into()],
                os_family: None,
            },
            retained_task_ids: vec![TaskId::new("ABCDEFGHJKMNPQRS").unwrap()],
        };
        let value = serde_json::to_value(&hello).unwrap();
        assert_eq!(value["inventory"]["slots"], 2);
        assert_eq!(value["retainedTaskIds"][0], "ABCDEFGHJKMNPQRS");
        assert_eq!(
            serde_json::from_value::<WorkerHelloPayload>(value).unwrap(),
            hello
        );
        assert!(serde_json::from_str::<WorkerHelloPayload>(
            r#"{"inventory":{"slots":1,"executors":[{"kind":"claude","models":[]}]},"unknownField":true}"#
        )
        .is_err());
    }

    #[test]
    fn wakeup_reserves_nothing_and_names_only_a_task() {
        let wakeup: HubWakeupPayload =
            serde_json::from_str(r#"{"taskId":"ABCDEFGHJKMNPQRS"}"#).unwrap();
        assert_eq!(wakeup.task_id.as_str(), "ABCDEFGHJKMNPQRS");
        assert!(serde_json::from_str::<HubWakeupPayload>(
            r#"{"taskId":"ABCDEFGHJKMNPQRS","eligibleSlotIds":["slot-1"]}"#
        )
        .is_err());
    }

    #[test]
    fn heartbeat_is_an_empty_liveness_payload_or_a_bounded_freshness_list() {
        let heartbeat: WorkerHeartbeatPayload = serde_json::from_str("{}").unwrap();
        assert_eq!(heartbeat, WorkerHeartbeatPayload::default());
        assert!(
            serde_json::from_str::<WorkerHeartbeatPayload>(r#"{"unknownField":true}"#).is_err()
        );
        let empty = serde_json::to_value(WorkerHeartbeatPayload::default()).unwrap();
        assert!(
            empty.get("liveTaskIds").is_none(),
            "an empty freshness list is omitted from the wire"
        );
        assert!(
            empty.get("inventory").is_none(),
            "ordinary heartbeats carry no inventory"
        );

        let sample = WorkerHeartbeatPayload {
            live_task_ids: vec![TaskId::new("ABCDEFGHJKMNPQRS").unwrap()],
            metrics: None,
            inventory: None,
        };
        let value = serde_json::to_value(&sample).unwrap();
        assert_eq!(value["liveTaskIds"][0], "ABCDEFGHJKMNPQRS");
        assert!(
            value.get("executionStates").is_none(),
            "a heartbeat carries no business state"
        );
        let decoded: WorkerHeartbeatPayload = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, sample);
    }

    #[test]
    fn heartbeat_can_carry_one_inventory_refresh() {
        let inventory = WorkerInventory {
            slots: 3,
            capabilities: vec!["docker".into()],
            executors: vec![ExecutorInventory {
                kind: ExecutorKind::Claude,
                name: None,
                models: vec!["claude-sonnet-5-5".into()],
            }],
            os_family: None,
        };
        let payload = WorkerHeartbeatPayload {
            live_task_ids: Vec::new(),
            metrics: None,
            inventory: Some(inventory.clone()),
        };
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["inventory"]["slots"], 3);
        assert_eq!(
            serde_json::from_value::<WorkerHeartbeatPayload>(value).unwrap(),
            payload
        );
        assert_eq!(
            serde_json::from_str::<WorkerHeartbeatPayload>(
                r#"{"inventory":{"slots":1,"executors":[]}}"#
            )
            .unwrap()
            .inventory,
            Some(WorkerInventory {
                slots: 1,
                capabilities: Vec::new(),
                executors: Vec::new(),
                os_family: None,
            })
        );
    }

    #[test]
    fn cancel_payloads_are_keyed_by_task_id() {
        let cancel = TaskCancelPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            reason: Some("operator".into()),
        };
        let value = serde_json::to_value(&cancel).unwrap();
        assert_eq!(value["taskId"], "ABCDEFGHJKMNPQRS");
        let ack = TaskCancelledAckPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            recorded: true,
        };
        assert_eq!(
            serde_json::to_value(&ack).unwrap(),
            serde_json::json!({ "taskId": "ABCDEFGHJKMNPQRS", "recorded": true })
        );
        assert!(serde_json::from_str::<TaskCancelledPayload>(
            r#"{"taskId":"t","unknownField":"d","state":"confirmed","reason":null}"#
        )
        .is_err());
    }

    #[test]
    fn connection_id_header_constant_is_the_contract_name() {
        assert_eq!(CONNECTION_ID_HEADER, "Myrlet-Connection-Id");
    }
}
