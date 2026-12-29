//! Fencing tests: a superseded WSS session can never mutate Hub state after a newer
//! connection is installed, while the current session keeps working.

use super::*;

use std::sync::Arc;

use protocol::{
    CancelState, CancelTaskRequest, ClaimTaskRequest, ExecutorInventory, ExecutorKind, SlotId,
    TaskCancelledPayload, TaskId, WorkerInventory,
};
use serde_json::json;
use store::HubStore;
use tokio::sync::mpsc;

use crate::config::HubConfig;
use crate::state::{LiveWorker, CONNECTION_QUEUE};
use protocol::MyrletHome;

const WORKER: &str = "0000000000000000";

/// One in-memory Hub with a paired, approved Worker. The returned `TempDir` must outlive
/// the `HubState` because it owns the configured `MYRLET_HOME`.
async fn hub_with_worker() -> (tempfile::TempDir, HubState, WorkerId) {
    let home = tempfile::tempdir().unwrap();
    let config = HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
        archive_retention_days: None,
        webhooks: Vec::new(),
        mcp: Default::default(),
    };
    let state = HubState::new(config, Arc::new(HubStore::open_in_memory().unwrap()));
    let worker_id = WorkerId::new(WORKER).unwrap();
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
                os_family: None,
            },
            now_ms(),
        )
        .await
        .unwrap();
    (home, state, worker_id)
}

/// Install a current connection and keep its receiver alive so the queue is open.
async fn install(
    state: &HubState,
    worker_id: &WorkerId,
    token: &str,
) -> mpsc::Receiver<crate::state::Outbound> {
    let (tx, rx) = mpsc::channel::<crate::state::Outbound>(CONNECTION_QUEUE);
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
        .get_worker(worker_id.clone(), state.online_map(), Default::default())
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
        &mut Liveness::new(0),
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
            store::access::Coordinator::admin(),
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
                capabilities: Vec::new(),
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
            store::access::Coordinator::admin(),
            now_ms(),
        )
        .await
        .unwrap();

    let _old = install(&state, &worker_id, "conn_old").await;
    let seen_after_install = last_seen(&state, &worker_id).await;
    let _new = install(&state, &worker_id, "conn_new").await;

    // Fire the old session's heartbeat and cancellation concurrently with the new one's.
    let (mut old_live, mut old_cancel_live) = (Liveness::new(0), Liveness::new(0));
    let (mut new_live, mut new_cancel_live) = (Liveness::new(0), Liveness::new(0));
    let old_heartbeat = dispatch(
        &state,
        &worker_id,
        "conn_old",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX - 1,
        &mut old_live,
    );
    let old_cancel = dispatch(
        &state,
        &worker_id,
        "conn_old",
        WorkerWireKind::TaskCancelled,
        cancelled_payload(&task.id),
        i64::MAX - 1,
        &mut old_cancel_live,
    );
    let new_heartbeat = dispatch(
        &state,
        &worker_id,
        "conn_new",
        WorkerWireKind::WorkerHeartbeat,
        json!({}),
        i64::MAX,
        &mut new_live,
    );
    let new_cancel = dispatch(
        &state,
        &worker_id,
        "conn_new",
        WorkerWireKind::TaskCancelled,
        cancelled_payload(&task.id),
        i64::MAX,
        &mut new_cancel_live,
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

#[test]
fn rejected_frame_logs_only_the_safe_reason_not_the_rejected_value() {
    use std::io::{Read, Seek};
    let mut output = tempfile::tempfile().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(output.try_clone().unwrap())
        .finish();
    let worker = WorkerId::new(WORKER).unwrap();
    let outcome = tracing::subscriber::with_default(subscriber, || {
        parse_envelope(r#"{"kind":"private-value-sentinel"}"#, &worker).unwrap_err()
    });
    assert!(matches!(outcome, FrameOutcome::ProtocolError(_)));
    let mut logged = String::new();
    output.rewind().unwrap();
    output.read_to_string(&mut logged).unwrap();
    assert!(logged.contains("worker frame rejected"));
    assert!(!logged.contains("private-value-sentinel"));
}

/// A frame that is not JSON, or names another Worker, closes `1008`
/// instead of being treated as an ordinary ignored frame.
#[test]
fn malformed_and_foreign_frames_are_protocol_errors() {
    let worker_id = WorkerId::new(WORKER).unwrap();
    assert_eq!(
        parse_envelope("not json", &worker_id),
        Err(FrameOutcome::ProtocolError(
            "worker frame is not valid JSON"
        ))
    );

    let frame = |worker: &str| {
        json!({
            "kind": "worker.heartbeat",
            "messageId": "msg_000000000000",
            "workerId": worker,
            "sentAtMs": 0,
            "payload": {},
        })
        .to_string()
    };
    let expected = "worker frame workerId does not match this session";
    assert_eq!(
        parse_envelope(&frame("0000000000010000"), &worker_id),
        Err(FrameOutcome::ProtocolError(expected))
    );

    // Valid JSON rejected by the closed schema keeps a protocol-shape diagnostic rather
    // than being reported as malformed JSON.
    let obsolete = json!({
        "kind": "worker.heartbeat",
        "messageId": "msg_000000000000",
        "workerId": WORKER,
        "v": 1,
        "sentAtMs": 0,
        "payload": {},
    })
    .to_string();
    assert_eq!(
        parse_envelope(&obsolete, &worker_id),
        Err(FrameOutcome::ProtocolError(
            "worker frame contains an unknown field"
        ))
    );
    let wrong_type = json!({
        "kind": "worker.heartbeat",
        "messageId": "msg_000000000000",
        "workerId": WORKER,
        "sentAtMs": "not-a-number",
        "payload": {},
    })
    .to_string();
    assert_eq!(
        parse_envelope(&wrong_type, &worker_id),
        Err(FrameOutcome::ProtocolError(
            "worker frame is not a valid protocol frame"
        ))
    );
}

/// A transient Store failure must not turn into an authoritative `recorded: false` ACK:
/// the Worker needs to keep the durable cancellation answer pending and retry later.
#[tokio::test(flavor = "multi_thread")]
async fn a_transient_store_failure_sends_no_cancellation_ack() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let (task, _event, _replayed) = state
        .store
        .create_task(
            "create".to_string(),
            serde_json::from_str(r#"{"title":"T","prompt":"p"}"#).unwrap(),
            store::access::Coordinator::admin(),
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
                capabilities: Vec::new(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    state
        .store
        .cancel_task(
            "cancel-for-store-failure".to_string(),
            task.id.clone(),
            CancelTaskRequest::default(),
            store::access::Coordinator::admin(),
            now_ms(),
        )
        .await
        .unwrap();
    let _conn = install(&state, &worker_id, "conn_live").await;
    state
        .store
        .execute_test_sql("DROP TABLE tasks".to_string())
        .await
        .unwrap();

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::TaskCancelled,
        cancelled_payload(&task.id),
        i64::MAX,
        &mut Liveness::new(0),
    )
    .await;
    assert_eq!(
        outcome,
        Dispatched::Ignored,
        "a transient store error must not be acknowledged as an authoritative refusal"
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
        &mut Liveness::new(0),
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
        &mut Liveness::new(0),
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
        &mut Liveness::new(0),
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

/// A current session's heartbeat may carry one latest-only inventory refresh, replacing the
/// stored inventory without a reconnect.
#[tokio::test(flavor = "multi_thread")]
async fn a_current_session_heartbeat_can_refresh_inventory() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let next = WorkerInventory {
        slots: 3,
        capabilities: vec!["docker".to_string()],
        executors: vec![ExecutorInventory {
            kind: ExecutorKind::Claude,
            name: None,
            models: vec!["claude-sonnet-5-5".to_string()],
        }],
        os_family: None,
    };
    let payload = json!({
        "inventory": {
            "slots": 3,
            "capabilities": ["docker"],
            "executors": [{ "kind": "claude", "models": ["claude-sonnet-5-5"] }]
        }
    });

    let admitted = last_seen(&state, &worker_id).await.unwrap();
    let mut liveness = Liveness::new(admitted);
    let due = admitted + LAST_SEEN_PERSIST_INTERVAL_MS;
    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        payload,
        due,
        &mut liveness,
    )
    .await;
    assert!(matches!(
        outcome,
        Dispatched::Reply {
            kind: WorkerWireKind::HubHeartbeatAck,
            ..
        }
    ));
    let stored = state
        .store
        .get_worker(worker_id.clone(), state.online_map(), Default::default())
        .await
        .unwrap();
    assert_eq!(stored.inventory, Some(next));
    assert_eq!(last_seen(&state, &worker_id).await, Some(due));
    assert!(matches!(
        beat(&state, &worker_id, due + 1, &mut liveness).await,
        Dispatched::Reply { .. }
    ));
    assert_eq!(last_seen(&state, &worker_id).await, Some(due));
}

/// A superseded session cannot refresh inventory; the current connection keeps its latest
/// stored value.
#[tokio::test(flavor = "multi_thread")]
async fn a_superseded_session_cannot_refresh_inventory() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _old = install(&state, &worker_id, "conn_old").await;
    let _new = install(&state, &worker_id, "conn_new").await;
    let before = state
        .store
        .get_worker(worker_id.clone(), state.online_map(), Default::default())
        .await
        .unwrap()
        .inventory;

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_old",
        WorkerWireKind::WorkerHeartbeat,
        json!({
            "inventory": {
                "slots": 3,
                "capabilities": [],
                "executors": [{ "kind": "claude", "models": [] }]
            }
        }),
        i64::MAX,
        &mut Liveness::new(0),
    )
    .await;
    assert_eq!(outcome, Dispatched::Superseded);
    let after = state
        .store
        .get_worker(worker_id.clone(), state.online_map(), Default::default())
        .await
        .unwrap()
        .inventory;
    assert_eq!(after, before);
}

/// An invalid inventory refresh is a protocol error and changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_heartbeat_inventory_is_a_protocol_error() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let before = state
        .store
        .get_worker(worker_id.clone(), state.online_map(), Default::default())
        .await
        .unwrap()
        .inventory;

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        json!({
            "inventory": {
                "slots": 257,
                "capabilities": [],
                "executors": []
            }
        }),
        i64::MAX,
        &mut Liveness::new(0),
    )
    .await;
    assert_eq!(
        outcome,
        Dispatched::ProtocolError("worker.heartbeat carries an invalid inventory")
    );
    let after = state
        .store
        .get_worker(worker_id.clone(), state.online_map(), Default::default())
        .await
        .unwrap()
        .inventory;
    assert_eq!(after, before);
}

/// A heartbeat whose last-seen write is due, from a session whose Worker is no longer
/// trusted, is refused and the session closes instead of acknowledging a write that stored
/// nothing. (Revocation itself also drops the live session under the connection fence.)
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
        &mut Liveness::new(0),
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
        let outcome = dispatch(
            &state,
            &worker_id,
            "conn_live",
            kind,
            json!({}),
            i64::MAX,
            &mut Liveness::new(0),
        )
        .await;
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
    let worker_id = WorkerId::new(WORKER).unwrap();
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

/// One empty heartbeat on `conn_live` at `now`.
async fn beat(
    state: &HubState,
    worker_id: &WorkerId,
    now: i64,
    liveness: &mut Liveness,
) -> Dispatched {
    let kind = WorkerWireKind::WorkerHeartbeat;
    dispatch(
        state,
        worker_id,
        "conn_live",
        kind,
        json!({}),
        now,
        liveness,
    )
    .await
}

/// Heartbeats inside the persistence interval refresh only in-memory liveness; the first one
/// past it stores the time, and the session end stores the newest heartbeat without
/// lowering a newer value another session already stored.
#[tokio::test(flavor = "multi_thread")]
async fn heartbeats_store_last_seen_at_most_once_per_interval() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let admitted = last_seen(&state, &worker_id).await.unwrap();
    let mut liveness = Liveness::new(admitted);

    let within = admitted + LAST_SEEN_PERSIST_INTERVAL_MS - 1;
    assert!(matches!(
        beat(&state, &worker_id, within, &mut liveness).await,
        Dispatched::Reply { .. }
    ));
    assert_eq!(last_seen(&state, &worker_id).await, Some(admitted));

    let due = admitted + LAST_SEEN_PERSIST_INTERVAL_MS;
    assert!(matches!(
        beat(&state, &worker_id, due, &mut liveness).await,
        Dispatched::Reply { .. }
    ));
    assert_eq!(last_seen(&state, &worker_id).await, Some(due));

    let latest = due + 5_000;
    assert!(matches!(
        beat(&state, &worker_id, latest, &mut liveness).await,
        Dispatched::Reply { .. }
    ));
    assert_eq!(last_seen(&state, &worker_id).await, Some(due));
    liveness.persist_final(&state, &worker_id).await;
    assert_eq!(last_seen(&state, &worker_id).await, Some(latest));

    // A late final write from an older session never lowers the stored time.
    let mut older = Liveness::new(admitted);
    older.seen_at_ms = admitted + 1;
    older.persist_final(&state, &worker_id).await;
    assert_eq!(last_seen(&state, &worker_id).await, Some(latest));
}

/// The sample is kept in memory as reported, without a Store lookup: attribution is checked
/// only when a full Task read projects it. An array beyond the bound is a protocol error
/// and replaces nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_heartbeat_live_presence_is_kept_as_reported_within_its_bound() {
    let (_home, state, worker_id) = hub_with_worker().await;
    let _conn = install(&state, &worker_id, "conn_live").await;
    let unknown = TaskId::new("0000000000000009").unwrap();
    let sample = |count: usize| {
        json!({
            "liveTaskIds": vec![unknown.as_str(); count],
        })
    };

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        sample(1),
        now_ms(),
        &mut Liveness::new(now_ms()),
    )
    .await;
    assert!(matches!(outcome, Dispatched::Reply { .. }));
    assert!(state.has_live_control(&worker_id, "conn_live", &unknown));

    let outcome = dispatch(
        &state,
        &worker_id,
        "conn_live",
        WorkerWireKind::WorkerHeartbeat,
        sample(MAX_LIVE_TASK_IDS_PER_HEARTBEAT + 1),
        now_ms(),
        &mut Liveness::new(now_ms()),
    )
    .await;
    assert_eq!(
        outcome,
        Dispatched::ProtocolError("worker.heartbeat carries too many liveTaskIds")
    );
    assert!(
        state.has_live_control(&worker_id, "conn_live", &unknown),
        "a rejected heartbeat replaces nothing"
    );
}
