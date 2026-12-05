//! Fencing tests: a superseded WSS session can never mutate Hub state after a newer
//! connection is installed, while the current session keeps working.

use super::*;

use std::sync::Arc;

use myrlet_protocol::{
    CancelState, CancelTaskRequest, ClaimTaskRequest, ExecutorKind, SlotId, TaskCancelledPayload,
    TaskId, WorkerInventory,
};
use myrlet_store::HubStore;
use serde_json::json;
use tokio::sync::mpsc;

use crate::config::HubConfig;
use crate::state::{LiveWorker, CONNECTION_QUEUE};
use myrlet_protocol::MyrletHome;

const ADMIN: &str = "hub-test-admin-token";
const WORKER: &str = "wkr_000000000000";

/// One in-memory Hub with a paired, approved Worker. The returned `TempDir` must outlive
/// the `HubState` because it owns the configured `MYRLET_HOME`.
async fn hub_with_worker() -> (tempfile::TempDir, HubState, WorkerId) {
    let home = tempfile::tempdir().unwrap();
    let config = HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        admin_token: ADMIN.to_string(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
    };
    let state = HubState::new(
        config,
        Arc::new(HubStore::open_in_memory().unwrap()),
        "hub_test".to_string(),
    );
    let worker_id = WorkerId::new(WORKER);
    state
        .store
        .pair_with_credential(worker_id.clone(), "credential".to_string(), now_ms())
        .await
        .unwrap();
    // A current connection needs a reported inventory so a Task can be claimed.
    state
        .store
        .record_inventory(
            worker_id.clone(),
            WorkerInventory {
                slots: 1,
                capabilities: vec!["shell".to_string()],
                executors: vec![ExecutorKind::Claude.into()],
            },
            now_ms(),
        )
        .await
        .unwrap();
    (home, state, worker_id)
}

/// Install a current connection and keep its receiver alive so the queue is open.
async fn install(state: &HubState, worker_id: &WorkerId, token: &str) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel::<String>(CONNECTION_QUEUE);
    state
        .register_connection(
            worker_id.clone(),
            LiveWorker {
                connection_id: token.to_string(),
                tx,
            },
        )
        .await;
    rx
}

/// The stored `last_seen_at_ms` for one Worker.
async fn last_seen(state: &HubState, worker_id: &WorkerId) -> Option<i64> {
    state
        .store
        .get_worker(worker_id.clone(), state.online_map())
        .await
        .unwrap()
        .last_seen_at_ms
}

fn cancelled_payload(task_id: &TaskId) -> Value {
    serde_json::to_value(TaskCancelledPayload {
        task_id: task_id.clone(),
        state: CancelState::Confirmed,
        reason: Some("stopped".to_string()),
    })
    .unwrap()
}

/// The race the fence closes: read a frame from the old session, install a newer current
/// session, then process the old frame. The stored seen state must stay unchanged and no
/// acknowledgement may be produced.
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_read_before_supersession_performs_no_mutation() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _old = install(&state, &worker_id, "conn_old").await;
    let before = last_seen(&state, &worker_id).await;

    // A newer connection is installed before the old frame is dispatched.
    let _new = install(&state, &worker_id, "conn_new").await;

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_old",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX,
    )
    .await;
    assert_eq!(outcome, Dispatched::Superseded);
    assert_eq!(
        last_seen(&state, &worker_id).await,
        before,
        "a superseded session never writes stored seen state"
    );
}

/// Concurrent old and new sessions: the old heartbeat and old `task.cancelled` have no
/// effect, while the current connection's heartbeat and cancellation still commit.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_superseded_session_cannot_heartbeat_or_report_cancellation() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let (task, _event, _replayed) = state
        .store
        .create_task(
            "create".to_string(),
            serde_json::from_str(r#"{"title":"T","prompt":"p"}"#).unwrap(),
            None,
            now_ms(),
        )
        .await
        .unwrap();
    state
        .store
        .claim_task(
            worker_id.clone(),
            ClaimTaskRequest {
                task_id: task.id.clone(),
                slot_id: SlotId::new("slot-1"),
                executor_kind: None,
            },
            now_ms(),
        )
        .await
        .unwrap();
    // A cancellation answer is only legitimate for a Task the Hub already holds as cancelled.
    state
        .store
        .cancel_task(
            "cancel-for-fence-test".to_string(),
            task.id.clone(),
            CancelTaskRequest::default(),
            None,
            now_ms(),
        )
        .await
        .unwrap();

    let _old = install(&state, &worker_id, "conn_old").await;
    let seen_after_install = last_seen(&state, &worker_id).await;
    let _new = install(&state, &worker_id, "conn_new").await;

    // Fire the old session's heartbeat and cancellation concurrently with the new one's.
    let old_heartbeat = dispatch(
        &state,
        &worker_id,
        "conn_old",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX - 1,
    );
    let old_cancel = dispatch(
        &state,
        &worker_id,
        "conn_old",
        WorkerWireKind::TaskCancelled,
        cancelled_payload(&task.id),
        i64::MAX - 1,
    );
    let new_heartbeat = dispatch(
        &state,
        &worker_id,
        "conn_new",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX,
    );
    let new_cancel = dispatch(
        &state,
        &worker_id,
        "conn_new",
        WorkerWireKind::TaskCancelled,
        cancelled_payload(&task.id),
        i64::MAX,
    );
    let (old_h, old_c, new_h, new_c) =
        tokio::join!(old_heartbeat, old_cancel, new_heartbeat, new_cancel);

    assert_eq!(old_h, Dispatched::Superseded);
    assert_eq!(old_c, Dispatched::Superseded);
    assert!(matches!(
        new_h,
        Dispatched::Reply {
            kind: WorkerWireKind::HubHeartbeatAck,
            ..
        }
    ));
    assert!(matches!(
        new_c,
        Dispatched::Reply {
            kind: WorkerWireKind::TaskCancelledAck,
            ..
        }
    ));

    // Seen state advanced by the current connection only; the old frame added nothing.
    assert_ne!(
        last_seen(&state, &worker_id).await,
        seen_after_install,
        "the current connection heartbeat is recorded"
    );
    // The cancellation answer was stored exactly once by the current connection.
    let stored = state.store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(stored.cancel_state, Some(CancelState::Confirmed));
    assert_eq!(stored.cancel_reason.as_deref(), Some("stopped"));
}

/// A frame that is not JSON, or names another Worker or protocol version, closes `1008`
/// instead of being treated as an ordinary ignored frame.
#[test]
fn malformed_and_foreign_frames_are_protocol_errors() {
    let worker_id = WorkerId::new(WORKER);
    assert_eq!(
        parse_envelope("not json", &worker_id),
        Err(FrameOutcome::ProtocolError(
            "worker frame is not valid JSON"
        ))
    );

    let frame = |version: &str, worker: &str| {
        json!({
            "v": version,
            "kind": "worker.heartbeat",
            "messageId": "msg_000000000000",
            "workerId": worker,
            "sentAtMs": 0,
            "payload": {},
        })
        .to_string()
    };
    let expected = "worker frame version or workerId does not match this session";
    assert_eq!(
        parse_envelope(
            &frame(WORKER_PROTOCOL_VERSION, "wkr_000000000001"),
            &worker_id
        ),
        Err(FrameOutcome::ProtocolError(expected))
    );
    assert_eq!(
        parse_envelope(&frame("myrlet.worker/0", WORKER), &worker_id),
        Err(FrameOutcome::ProtocolError(expected))
    );
}

/// A `task.cancelled` frame whose payload does not decode is a protocol error, not an
/// inapplicable frame that leaves the session open.
#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_cancelled_payload_is_a_protocol_error() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::TaskCancelled,
        json!({ "taskId": 7 }),
        i64::MAX,
    )
    .await;
    assert_eq!(
        outcome,
        Dispatched::ProtocolError("task.cancelled payload is invalid")
    );
}

/// A heartbeat payload that does not match its typed schema is a protocol error and must
/// not extend the lease, even though the envelope itself decoded.
#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_heartbeat_payload_is_a_protocol_error() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let before = last_seen(&state, &worker_id).await;

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        json!({ "unexpected": true }),
        i64::MAX,
    )
    .await;
    assert_eq!(
        outcome,
        Dispatched::ProtocolError("worker.heartbeat payload is invalid")
    );
    assert_eq!(
        last_seen(&state, &worker_id).await,
        before,
        "an invalid heartbeat never refreshes the lease"
    );
}

/// A current session's heartbeat still works normally.
#[tokio::test(flavor = "multi_thread")]
async fn a_current_session_heartbeats() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX,
    )
    .await;
    assert!(matches!(
        outcome,
        Dispatched::Reply {
            kind: WorkerWireKind::HubHeartbeatAck,
            ..
        }
    ));
    assert_eq!(last_seen(&state, &worker_id).await, Some(i64::MAX));
}

/// A heartbeat from a session whose Worker is no longer trusted is refused and the
/// session closes, instead of acknowledging a liveness write that stored nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_workers_heartbeat_closes_the_session() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let before = last_seen(&state, &worker_id).await;
    state
        .store
        .revoke_worker(worker_id.clone(), now_ms())
        .await
        .unwrap();

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX,
    )
    .await;
    assert_eq!(outcome, Dispatched::Close);
    assert_eq!(
        last_seen(&state, &worker_id).await,
        before,
        "a revoked Worker's heartbeat stores no liveness"
    );
}

/// Only valid worker-originated frames may extend the lease. Hub-to-Worker frames and a
/// duplicate hello are ignored instead of being treated as accepted liveness.
#[tokio::test(flavor = "multi_thread")]
async fn unexpected_frames_are_ignored_without_refreshing_the_lease() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let before = last_seen(&state, &worker_id).await;

    for kind in [
        WorkerWireKind::WorkerHello,
        WorkerWireKind::HubWelcome,
        WorkerWireKind::HubHeartbeatAck,
        WorkerWireKind::HubWakeup,
        WorkerWireKind::TaskCancel,
        WorkerWireKind::TaskCancelledAck,
    ] {
        let outcome = dispatch(&state, &worker_id, "conn_live", kind, json!({}), i64::MAX).await;
        assert_eq!(outcome, Dispatched::Ignored, "{kind:?}");
    }
    assert_eq!(
        last_seen(&state, &worker_id).await,
        before,
        "an unexpected frame never refreshes the lease"
    );
}

/// A confirmed loss of authority closes the session, while a transient Store failure
/// neither acknowledges an uncommitted observation nor pretends authority was lost.
#[test]
fn transient_heartbeat_storage_errors_are_classified_separately() {
    let worker_id = WorkerId::new(WORKER);
    assert_eq!(
        heartbeat_outcome(Err(StoreError::Unauthorized), &worker_id, i64::MAX),
        Dispatched::Close
    );
    assert_eq!(
        heartbeat_outcome(Err(StoreError::InvalidTransition), &worker_id, i64::MAX),
        Dispatched::Ignored,
        "a non-authority failure gets no ACK and does not refresh the lease"
    );
    assert!(matches!(
        heartbeat_outcome(Ok(()), &worker_id, i64::MAX),
        Dispatched::Reply {
            kind: WorkerWireKind::HubHeartbeatAck,
            ..
        }
    ));
}
