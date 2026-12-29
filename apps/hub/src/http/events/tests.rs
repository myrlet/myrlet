use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use protocol::{MyrletHome, PermissionTier, WorkerId, WorkerUpdateRequest};

use super::*;
use crate::config::HubConfig;

fn test_state() -> (HubState, WorkerId) {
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
    let store = Arc::new(store::HubStore::open_in_memory().unwrap());
    let state = HubState::new(config, store);
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    (state, worker_id)
}

/// The drain must take effect even when no SSE stream is open to observe it.
#[tokio::test]
async fn shutdown_is_observed_without_any_open_stream() {
    let (state, _) = test_state();
    assert!(!state.is_shutting_down());
    state.begin_shutdown();
    assert!(state.is_shutting_down());
    assert!(*state.shutdown_signal().borrow());
}

/// A stream opened after the drain began must end immediately, not wait for a change.
///
/// `watch::Receiver::changed()` only reports a change that happens after subscribing,
/// so a late subscriber would otherwise wait forever and keep the Hub alive past its
/// drain budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_ends_a_stream_created_after_drain_began() {
    let (state, _worker_id) = test_state();
    state.begin_shutdown();
    let auth = owner(&state, &_worker_id).await;
    let stream = event_stream(
        state.clone(),
        auth,
        Duration::from_secs(300),
        StreamStart::Live(state.events.subscribe()),
    );
    tokio::pin!(stream);
    let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("a stream created during the drain must end instead of hanging");
    assert!(
        ended.is_none(),
        "a stream created during the drain ends without a frame"
    );
}

/// An owner-tier Worker credential already bound in the store.
async fn owner(state: &HubState, worker_id: &WorkerId) -> StreamAuth {
    let token = "owner-credential".to_string();
    state
        .store
        .pair_with_credential(worker_id.clone(), token.clone(), 1)
        .await
        .unwrap();
    state
        .store
        .update_worker_attributes(
            worker_id.clone(),
            WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            1,
        )
        .await
        .unwrap();
    StreamAuth::Worker {
        worker_id: worker_id.clone(),
        token,
    }
}

/// One openable Task, so a test can publish a live event through the store.
fn task_definition(title: &str) -> protocol::TaskDefinition {
    protocol::TaskDefinition {
        client_ref: None,
        parent_task_id: None,
        source_task_id: None,
        dependencies: Vec::new(),
        space_id: protocol::SpaceId::new("general"),
        priority: protocol::TaskPriority::Normal,
        tags: Vec::new(),
        title: title.into(),
        prompt: "p".into(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: Default::default(),
        execution: Default::default(),
        metadata: Default::default(),
        role: None,
        handle: None,
        presence: Default::default(),
    }
}

/// The safety tick must end a Worker stream whose authority changed with no trust event.
///
/// The stream is established and proven live first; only then is the Worker demoted
/// straight in the store. The initial check and the trust-event path cannot see that,
/// so the stream can only end on the periodic recheck.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_safety_tick_ends_a_stream_that_lost_authority_silently() {
    let (state, worker_id) = test_state();
    let auth = owner(&state, &worker_id).await;

    let stream = event_stream(
        state.clone(),
        auth,
        Duration::from_millis(50),
        StreamStart::Live(state.events.subscribe()),
    );
    tokio::pin!(stream);

    // Prove the stream is live before demoting its credential.
    let (_, event, _) = state
        .store
        .create_task(
            "live-key".into(),
            task_definition("live"),
            store::access::Coordinator::admin(),
            2,
        )
        .await
        .unwrap();
    let committed = event.len();
    assert!(committed > 0, "the mutation committed at least one event");
    state.publish_events(event);
    for _ in 0..committed {
        let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("an authorized stream delivers a committed event");
        assert!(
            first.is_some(),
            "the live event reaches the stream: {first:?}"
        );
    }

    // Demote at the store: no trust event is published, so only the tick can see it.
    state
        .store
        .update_worker_attributes(
            worker_id.clone(),
            WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            3,
        )
        .await
        .unwrap();

    let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the safety tick must fire");
    assert!(
        ended.is_none(),
        "a lost-authority stream ends without a frame"
    );
}

#[tokio::test]
async fn lagged_readers_disconnect_instead_of_accumulating_history() {
    let (state, id) = test_state();
    let auth = owner(&state, &id).await;
    let stream = event_stream(
        state.clone(),
        auth,
        Duration::from_secs(60),
        StreamStart::Live(state.events.subscribe()),
    );
    tokio::pin!(stream);
    for n in 0..200 {
        state.publish_event(Some(protocol::HubEventEnvelope {
            kind: "task.updated".into(),
            created_at_ms: n,
            payload: serde_json::json!({}),
        }));
    }
    assert!(stream.next().await.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribers_receive_identical_wire_frames_in_order() {
    let (state, worker_id) = test_state();
    let auth = owner(&state, &worker_id).await;
    let first = event_stream(
        state.clone(),
        auth.clone(),
        Duration::from_secs(60),
        StreamStart::Live(state.events.subscribe()),
    )
    .take(2);
    let second = event_stream(
        state.clone(),
        auth,
        Duration::from_secs(60),
        StreamStart::Live(state.events.subscribe()),
    )
    .take(2);

    for (created_at_ms, task_id) in [(10, "first"), (20, "second")] {
        state.events.publish(protocol::HubEventEnvelope {
            kind: "task.updated".into(),
            created_at_ms,
            payload: serde_json::json!({
                "taskId": task_id,
                "message": "line\n\"quoted\" café",
            }),
        });
    }

    let first_response = Sse::new(first).into_response();
    let first_bytes = axum::body::to_bytes(first_response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let second_response = Sse::new(second).into_response();
    let second_bytes = axum::body::to_bytes(second_response.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert_eq!(first_bytes, second_bytes);

    let text = std::str::from_utf8(&first_bytes).unwrap();
    let data: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect();
    assert_eq!(data.len(), 2);
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("event: "))
            .collect::<Vec<_>>(),
        vec!["event: task.updated", "event: task.updated"]
    );

    let events: Vec<protocol::HubStreamEvent> = data
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events
            .iter()
            .map(|event| event.event_seq)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.created_at_ms)
            .collect::<Vec<_>>(),
        vec![10, 20]
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.payload["taskId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["first", "second"]
    );
    assert_eq!(events[0].payload["message"], "line\n\"quoted\" café");
    assert!(events
        .iter()
        .all(|event| event.epoch_id == events[0].epoch_id));
    for (line, event) in data.iter().zip(&events) {
        assert_eq!(*line, serde_json::to_string(event).unwrap());
    }
}

#[test]
fn task_and_telemetry_hints_do_not_trigger_a_credential_read() {
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    let owner = StreamAuth::Worker {
        worker_id: worker_id.clone(),
        token: String::new(),
    };
    let web = StreamAuth::Admin(auth::AdminCredential::Web {
        session: String::new(),
    });
    let payload = serde_json::json!({"workerId":worker_id});
    for kind in ["task.activity", "task.progress", "worker.metrics_reported"] {
        assert!(!affects_authority(&owner, kind, &payload));
        assert!(!affects_authority(&web, kind, &payload));
    }
    assert!(affects_authority(&owner, "worker.updated", &payload));
    assert!(affects_authority(&web, "admin.web_token_changed", &payload));
}

#[tokio::test]
async fn a_demotion_between_admission_and_subscription_fences_the_first_hint() {
    let (state, id) = test_state();
    let credential = owner(&state, &id).await;
    state
        .store
        .update_worker_attributes(
            id,
            WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            2,
        )
        .await
        .unwrap();
    let stream = event_stream(
        state.clone(),
        credential,
        Duration::from_secs(60),
        StreamStart::Live(state.events.subscribe()),
    );
    tokio::pin!(stream);
    state.publish_event(Some(protocol::HubEventEnvelope {
        kind: "task.updated".into(),
        created_at_ms: 3,
        payload: serde_json::json!({}),
    }));
    assert!(tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .is_none());
}

fn positioned_events(state: &HubState, start: i64, count: i64) {
    for offset in 0..count {
        state.publish_event(Some(protocol::HubEventEnvelope {
            kind: "task.updated".into(),
            created_at_ms: start + offset,
            payload: serde_json::json!({}),
        }));
    }
}

/// A resumed reader that lags past the live backlog must revalidate its credential before
/// skipping missed events, because the skipped interval could contain a revocation/demotion.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lagging_resumed_stream_revalidates_before_skipping_missed_events() {
    let (state, worker_id) = test_state();
    let auth = owner(&state, &worker_id).await;
    positioned_events(&state, 1, 1);
    let stream = event_stream(
        state.clone(),
        auth,
        Duration::from_secs(60),
        StreamStart::Resume(state.events.resume(0, None)),
    );
    tokio::pin!(stream);
    let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("the initial replay yields promptly");
    assert!(
        first.is_some(),
        "the authorized stream yields its first frame"
    );

    positioned_events(&state, 2, 200);
    let revoke = state
        .store
        .revoke_worker(worker_id, 1_000)
        .await
        .expect("revoke worker");
    state.publish_event(Some(revoke));

    let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the lagged stream must settle instead of hanging");
    assert!(
        ended.is_none(),
        "a revoked reader must not receive catch-up frames after lag"
    );
}

/// A long initial replay batch must still run the periodic authority revalidation check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_replay_revalidates_authority_between_frames() {
    let (state, worker_id) = test_state();
    let auth = owner(&state, &worker_id).await;
    positioned_events(&state, 1, 10);
    let stream = event_stream(
        state.clone(),
        auth,
        Duration::from_millis(50),
        StreamStart::Resume(state.events.resume(0, None)),
    );
    tokio::pin!(stream);
    let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("the initial replay yields promptly");
    assert!(first.is_some());

    tokio::time::sleep(Duration::from_millis(80)).await;
    state
        .store
        .revoke_worker(worker_id, 1_000)
        .await
        .expect("revoke worker");
    let ended = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("replay ends when authority is lost");
    assert!(
        ended.is_none(),
        "the replay safety tick must stop a revoked reader between frames"
    );
}

/// A downgrade that lands while a resumable stream is replaying must end the
/// stream before its next privileged frame, rather than redrawing stale state.
#[tokio::test]
async fn a_downgrade_during_resume_stops_before_the_next_privileged_frame() {
    let (state, worker_id) = test_state();
    let auth = owner(&state, &worker_id).await;

    state.publish_event(Some(protocol::HubEventEnvelope {
        kind: "task.updated".into(),
        created_at_ms: 1,
        payload: serde_json::json!({}),
    }));
    state.publish_event(Some(protocol::HubEventEnvelope {
        kind: "worker.updated".into(),
        created_at_ms: 2,
        payload: serde_json::json!({ "workerId": worker_id }),
    }));
    state.publish_event(Some(protocol::HubEventEnvelope {
        kind: "task.updated".into(),
        created_at_ms: 3,
        payload: serde_json::json!({}),
    }));

    let stream = event_stream(
        state.clone(),
        auth,
        Duration::from_secs(60),
        StreamStart::Resume(state.events.resume(0, None)),
    );
    tokio::pin!(stream);
    let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("the initial replay yields promptly");
    assert!(first.is_some(), "the authorized prefix is delivered");

    // Demote after the first replayed frame but before the trust signal in the
    // same batch. The trust signal forces reauthorization before the later
    // privileged frame can be emitted.
    state
        .store
        .update_worker_attributes(
            worker_id,
            WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            4,
        )
        .await
        .unwrap();

    let ended = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .expect("the replay stops promptly after the downgrade");
    assert!(
        ended.is_none(),
        "a downgraded replay must not redraw the remaining privileged frames"
    );
}
