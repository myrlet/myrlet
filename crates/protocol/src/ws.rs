//! Worker WSS frame envelope and typed payloads for the closed V1 11-kind matrix
//! (`worker-protocol.md#minimal-wss-frame-matrix`).
//!
//! The Hub keeps one in-memory current connection per Worker and hands it an opaque
//! `connectionId` in `hub.welcome`.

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

/// Closed set of the 11 V1 Worker WSS frame kinds: the nine base kinds plus the live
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

/// `hub.welcome`: the in-memory `connectionId` and the fixed timings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HubWelcomePayload {
    pub worker_id: WorkerId,
    pub connection_id: String,
    pub heartbeat_interval_ms: u64,
    pub lease_ttl_ms: u64,
}

/// The Worker-observed availability of one live manual execution.
///
/// This is an ephemeral observation projected onto Task detail reads, not a Task status and
/// not a business verdict. `running` has an active native turn or accepted work pending;
/// `idle` has usable native control with no active turn or pending work; `closing` has an
/// accepted graceful Close draining, or native closing already started. Unknown is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionState {
    Running,
    Idle,
    Closing,
}

wire_tokens! {
    ExecutionState {
        Running => "running",
        Idle => "idle",
        Closing => "closing",
    }
}

/// One bounded execution-state sample in a `worker.heartbeat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionStateSample {
    pub task_id: TaskId,
    pub state: ExecutionState,
}

/// `worker.heartbeat`: connection liveness, optionally carrying the current sample of the
/// Worker's own live manual executions. It never resends inventory or Task IDs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerHeartbeatPayload {
    /// One entry per live manual execution, bounded by the Worker's own live executions;
    /// omitted entirely when the Worker holds none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub execution_states: Vec<ExecutionStateSample>,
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
    use crate::inventory::ExecutorKind;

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
            v: crate::WORKER_PROTOCOL_VERSION.to_string(),
            kind,
            message_id: "msg_1".into(),
            worker_id: WorkerId::new("0000000000000000"),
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
        assert_eq!(value["v"], crate::WORKER_PROTOCOL_VERSION);
        assert_eq!(value["messageId"], "msg_1");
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
            worker_id: WorkerId::new("0000000000000000"),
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
            },
            retained_task_ids: vec![TaskId::new("task_1")],
        };
        let value = serde_json::to_value(&hello).unwrap();
        assert_eq!(value["inventory"]["slots"], 2);
        assert_eq!(value["retainedTaskIds"][0], "task_1");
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
        let wakeup: HubWakeupPayload = serde_json::from_str(r#"{"taskId":"task_1"}"#).unwrap();
        assert_eq!(wakeup.task_id.as_str(), "task_1");
        assert!(serde_json::from_str::<HubWakeupPayload>(
            r#"{"taskId":"task_1","eligibleSlotIds":["slot-1"]}"#
        )
        .is_err());
    }

    #[test]
    fn heartbeat_is_an_empty_liveness_payload_or_a_bounded_observation() {
        let heartbeat: WorkerHeartbeatPayload = serde_json::from_str("{}").unwrap();
        assert_eq!(heartbeat, WorkerHeartbeatPayload::default());
        assert!(
            serde_json::from_str::<WorkerHeartbeatPayload>(r#"{"unknownField":true}"#).is_err()
        );
        assert!(
            serde_json::to_value(WorkerHeartbeatPayload::default())
                .unwrap()
                .get("executionStates")
                .is_none(),
            "an empty observation is omitted from the wire"
        );

        let sample = WorkerHeartbeatPayload {
            execution_states: vec![ExecutionStateSample {
                task_id: TaskId::new("task_1"),
                state: ExecutionState::Idle,
            }],
        };
        let value = serde_json::to_value(&sample).unwrap();
        assert_eq!(value["executionStates"][0]["taskId"], "task_1");
        assert_eq!(value["executionStates"][0]["state"], "idle");
        let decoded: WorkerHeartbeatPayload = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, sample);
        assert!(serde_json::from_str::<ExecutionState>(r#""hold""#).is_err());
        for state in [
            ExecutionState::Running,
            ExecutionState::Idle,
            ExecutionState::Closing,
        ] {
            assert_eq!(ExecutionState::parse(state.as_str()), Some(state));
        }
    }

    #[test]
    fn cancel_payloads_are_keyed_by_task_id() {
        let cancel = TaskCancelPayload {
            task_id: TaskId::new("task_1"),
            reason: Some("operator".into()),
        };
        let value = serde_json::to_value(&cancel).unwrap();
        assert_eq!(value["taskId"], "task_1");
        let ack = TaskCancelledAckPayload {
            task_id: TaskId::new("task_1"),
            recorded: true,
        };
        assert_eq!(
            serde_json::to_value(&ack).unwrap(),
            serde_json::json!({ "taskId": "task_1", "recorded": true })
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
