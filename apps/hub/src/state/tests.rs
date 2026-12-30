use super::*;
use protocol::{ControlOperation, MyrletHome, TaskId};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

fn state() -> (tempfile::TempDir, HubState) {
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
    (home, state)
}

#[test]
fn shutdown_closes_sessions_and_refuses_late_handshakes() {
    let (_home, state) = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    let install = |connection: &str| {
        let (tx, rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: connection.into(),
                tx,
            },
        );
        rx
    };
    let current = install("current");
    state.begin_shutdown();
    assert!(current.is_closed());
    let late = install("late");
    assert!(late.is_closed());
    assert!(!state.is_online(&worker));
}

#[test]
fn unregister_drops_only_the_departing_presence_sample() {
    let (_home, state) = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    let task = TaskId::new("0000000000000001").unwrap();
    let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "current".into(),
            tx,
        },
    );
    state.set_live_presence(&worker, "current", Some(vec![task.clone()]));
    state.unregister_connection(&worker, "previous");
    assert!(state.proves_live_control(&worker, &task));
    state.unregister_connection(&worker, "current");
    assert!(!state.is_online(&worker));
    assert!(
        !state.proves_live_control(&worker, &task),
        "a departed connection proves no live control"
    );
}

fn sample(seq: u64) -> protocol::WorkerMetricSample {
    serde_json::from_value(serde_json::json!({
        "sampleSeq": seq,
        "sampledAtMs": 1_000,
        "intervalMs": 10_000,
        "scope": "container",
        "cpu": {"usageCores": 1.0, "capacityCores": 2.0},
        "memory": {"usedBytes": 1, "capacityBytes": 2},
        "disk": {
            "totalBytes": 10,
            "availableBytes": 5,
            "readBytesPerSecond": 1.0,
            "writeBytesPerSecond": 2.0
        }
    }))
    .unwrap()
}

#[tokio::test]
async fn a_heartbeat_cannot_restore_snapshots_after_a_forced_disconnect() {
    let (_home, state) = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    let task = TaskId::new("0000000000000001").unwrap();
    let (tx, _rx) = mpsc::channel(1);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "old".into(),
            tx,
        },
    );
    assert!(state.send_or_reconnect(&worker, "queued".into()));
    // A cancellation overflows the queue while the heartbeat is waiting on the store.
    state
        .fenced(&worker, "old", || async {
            assert!(!state.send_or_reconnect(&worker, "overflow".into()));
            assert!(!state.record_heartbeat(&worker, "old", vec![task], Some(sample(5)), 5));
        })
        .await
        .expect("the heartbeat entered the fence");
    assert!(state.metrics.latest(&worker).is_none());
    assert!(state.live_presence.read().unwrap().is_empty());
}

/// Old unregister cleanup after a replacement is installed must leave the replacement
/// online, keep its presence and metrics, and publish no stale offline invalidation.
#[test]
fn old_unregister_cleanup_cannot_touch_the_replacement_connection() {
    let (_home, state) = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    let task = TaskId::new("0000000000000001").unwrap();
    let (old_tx, _old_rx) = mpsc::channel(CONNECTION_QUEUE);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "old".into(),
            tx: old_tx,
        },
    );
    state.set_live_presence(&worker, "old", Some(vec![task.clone()]));
    state.metrics.record(worker.clone(), sample(1), 1);

    let mut events = state.events.subscribe();
    let (new_tx, _new_rx) = mpsc::channel(CONNECTION_QUEUE);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "new".into(),
            tx: new_tx,
        },
    );
    state.set_live_presence(&worker, "new", Some(vec![task.clone()]));
    state.metrics.record(worker.clone(), sample(2), 2);

    state.unregister_connection(&worker, "old");
    assert!(state.is_online(&worker), "the replacement stays online");
    assert!(
        state.proves_live_control(&worker, &task),
        "the replacement keeps its live-presence sample"
    );
    assert_eq!(
        state.metrics.latest(&worker).unwrap().sample.sample_seq,
        2,
        "the replacement keeps its metric sample"
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

/// A live Task ID is paired with the Worker that reported it: a foreign Worker's live ID
/// never makes another Worker's Task controllable, and a superseded connection's sample is
/// never read.
#[test]
fn live_control_is_keyed_by_the_reporting_worker() {
    let (_home, state) = state();
    let owner = WorkerId::new("0000000000000000").unwrap();
    let stranger = WorkerId::new("0000000000000009").unwrap();
    let task = TaskId::new("0000000000000001").unwrap();
    for (worker, connection) in [(&owner, "owner_conn"), (&stranger, "stranger_conn")] {
        let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: connection.into(),
                tx,
            },
        );
    }
    // Only the stranger reports the Task live.
    state.set_live_presence(&stranger, "stranger_conn", Some(vec![task.clone()]));
    assert!(
        !state.proves_live_control(&owner, &task),
        "the claiming Worker does not prove live control"
    );
    let pairs = state.live_controls();
    assert!(pairs.contains(&(stranger.clone(), task.clone())));
    assert!(!pairs.contains(&(owner.clone(), task.clone())));

    // A superseded connection's stale sample never counts even before removal.
    state.set_live_presence(&stranger, "old_conn", Some(vec![task.clone()]));
    assert!(!state.proves_live_control(&stranger, &task));
}

#[tokio::test]
async fn worker_offline_notification_is_emitted_once_and_suppressed_on_replacement_or_shutdown() {
    let (_home, state) = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "current".into(),
            tx,
        },
    );
    let mut events = state.events.subscribe();
    state.unregister_connection(&worker, "current");
    let mut found_offline = false;
    while let Ok(event) = events.try_recv() {
        let event = event.event();
        if event.kind == "worker.offline" {
            assert_eq!(event.payload["name"], "worker.offline");
            assert_eq!(event.payload["data"]["worker_id"], worker.as_str());
            assert!(event.payload["eventId"]
                .as_str()
                .is_some_and(|id| id.starts_with("evt_")));
            found_offline = true;
        }
    }
    assert!(
        found_offline,
        "disconnect publishes one unified worker.offline notification"
    );

    // A replacement connection keeps the Worker online; the old session emits nothing.
    let (old_tx, _old_rx) = mpsc::channel(CONNECTION_QUEUE);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "old".into(),
            tx: old_tx,
        },
    );
    let mut events = state.events.subscribe();
    let (new_tx, _new_rx) = mpsc::channel(CONNECTION_QUEUE);
    state.install_connection(
        worker.clone(),
        LiveWorker {
            connection_id: "new".into(),
            tx: new_tx,
        },
    );
    while let Ok(event) = events.try_recv() {
        assert_ne!(
            event.event().kind,
            "worker.offline",
            "replacement connection must not emit worker.offline"
        );
    }

    // Graceful shutdown disconnects every Worker without the offline anomaly.
    let mut events = state.events.subscribe();
    state.begin_shutdown();
    state.unregister_connection(&worker, "new");
    while let Ok(event) = events.try_recv() {
        assert_ne!(
            event.event().kind,
            "worker.offline",
            "graceful shutdown suppresses worker.offline"
        );
    }
}

/// A poisoned connection map must still drop the revoked Worker instead of silently
/// keeping the stale session alive.
#[test]
fn poisoning_the_connection_lock_does_not_disable_disconnect() {
    let (_home, state) = state();
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    let (tx, _rx) = mpsc::channel::<Outbound>(CONNECTION_QUEUE);
    state.install_connection(
        worker_id.clone(),
        LiveWorker {
            connection_id: "conn_live".to_string(),
            tx,
        },
    );
    assert!(state.is_online(&worker_id));

    let poisoned = catch_unwind(AssertUnwindSafe(|| {
        let _guard = state.connections.write().unwrap();
        panic!("poison the connection lock");
    }));
    assert!(poisoned.is_err());

    state.disconnect_worker(&worker_id);
    assert!(
        !state.is_online(&worker_id),
        "revoke still removes the entry from a poisoned map"
    );
}

/// A send that fits the outbound queue keeps the connection installed.
#[test]
fn a_send_to_a_live_connection_keeps_it_online() {
    let (_home, state) = state();
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    let (tx, mut rx) = mpsc::channel::<Outbound>(CONNECTION_QUEUE);
    state.install_connection(
        worker_id.clone(),
        LiveWorker {
            connection_id: "conn_live".to_string(),
            tx,
        },
    );

    assert!(state.send_or_reconnect(&worker_id, "frame".into()));
    assert!(state.is_online(&worker_id));
    assert_eq!(rx.try_recv().unwrap().frame, "frame");
}

/// A full outbound queue removes exactly the live connection so the Worker reconnects
/// and `worker.hello` replay redelivers the durable state; pending controls settle as
/// offline instead of waiting for a socket that is being closed.
#[tokio::test]
async fn a_full_outbound_queue_forces_the_connection_to_reconnect() {
    let (_home, state) = state();
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    let (tx, mut rx) = mpsc::channel::<Outbound>(1);
    state.install_connection(
        worker_id.clone(),
        LiveWorker {
            connection_id: "conn_live".to_string(),
            tx,
        },
    );
    assert!(state.send_or_reconnect(&worker_id, "queued".into()));
    assert!(state.is_online(&worker_id));

    let waiter = state
        .queue_control(
            &worker_id,
            &TaskControlPayload {
                task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                request_id: "req_1".to_string(),
                operation: ControlOperation::Append,
                message: Some("more".into()),
                after_round: None,
            },
            "msg_control",
            "control".into(),
        )
        .unwrap();

    // The one-slot queue is full: that same connection is removed, never a replacement.
    assert!(!state.send_or_reconnect(&worker_id, "overflow".into()));
    assert!(!state.is_online(&worker_id));
    let answer = waiter.wait().await;
    assert_eq!(answer.outcome, ControlOutcome::Unavailable);
    assert_eq!(answer.reason, Some(ControlReason::WorkerOffline));

    // Only the first frame was queued; the overflow frame is never delivered.
    assert_eq!(rx.try_recv().unwrap().frame, "queued");
    assert!(rx.try_recv().is_err());
    // With no live connection left there is nothing more to force.
    assert!(!state.send_or_reconnect(&worker_id, "late".into()));
}

#[test]
fn queue_control_without_a_connection_answers_worker_offline() {
    let (_home, state) = state();
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    let answer = state
        .queue_control(
            &worker_id,
            &TaskControlPayload {
                task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                request_id: "req_offline".into(),
                operation: ControlOperation::Append,
                message: Some("more".into()),
                after_round: None,
            },
            "msg_offline",
            "control".into(),
        )
        .unwrap_err();
    assert_eq!(answer.outcome, ControlOutcome::Unavailable);
    assert_eq!(answer.reason, Some(ControlReason::WorkerOffline));
    assert_eq!(state.control.pending_for(&worker_id), 0);
}

#[tokio::test]
async fn per_worker_fences_are_weak_and_pruned_after_use() {
    let (_home, state) = state();
    let first = WorkerId::new("0000000000000000").unwrap();
    let second = WorkerId::new("0000000000000001").unwrap();

    let held = state.fence(&first).await;
    let mut waiter = tokio::spawn({
        let state = state.clone();
        let first = first.clone();
        async move {
            let _guard = state.fence(&first).await;
        }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut waiter)
            .await
            .is_err(),
        "a second caller must contend on the same held fence"
    );
    drop(held);
    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .unwrap()
        .unwrap();

    let _second = state.fence(&second).await;
    let fences = state.fences.lock().unwrap();
    assert_eq!(fences.len(), 1, "dead weak fence entries are pruned");
    assert!(!fences.contains_key(&first));
    assert!(fences.contains_key(&second));
}
