use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use myrlet_protocol::{MyrletHome, PermissionTier, WorkerId, WorkerUpdateRequest};

use super::*;
use crate::config::HubConfig;

fn test_state() -> (HubState, WorkerId) {
    let home = tempfile::tempdir().unwrap();
    let config = HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
    };
    let store = Arc::new(myrlet_store::HubStore::open_in_memory().unwrap());
    let state = HubState::new(config, store, "hub_test".to_string());
    let worker_id = WorkerId::new("wkr_000000000000");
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
    let cursor = state.store.latest_seq().await.unwrap();
    // No backfill and no live event: only the shutting-down check can end this stream.
    let stream = event_stream(
        state.clone(),
        None,
        cursor,
        Vec::new(),
        state.events_tx.subscribe(),
        state.shutdown_signal(),
        Duration::from_secs(300),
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
fn task_definition(title: &str) -> myrlet_protocol::TaskDefinition {
    myrlet_protocol::TaskDefinition {
        client_ref: None,
        parent_task_id: None,
        source_task_id: None,
        dependencies: Vec::new(),
        space_id: myrlet_protocol::SpaceId::new("general"),
        tags: Vec::new(),
        title: title.into(),
        prompt: "p".into(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: Default::default(),
        execution: Default::default(),
        repeat: false,
        metadata: Default::default(),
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

    let cursor = state.store.latest_seq().await.unwrap();
    let stream = event_stream(
        state.clone(),
        Some(auth),
        cursor,
        Vec::new(),
        state.events_tx.subscribe(),
        state.shutdown_signal(),
        // A tick that fires well before the demotion still reauthorizes successfully,
        // so only the tick after the demotion ends the stream.
        Duration::from_millis(50),
    );
    tokio::pin!(stream);

    // Prove the stream is operational: it delivers every committed event, so the pre-replay
    // check passed and it is not already dead.
    let (_, event, _) = state
        .store
        .create_task("live-key".into(), task_definition("live"), None, 2)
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

/// The deadline is consulted while the stream is still replaying, not only afterwards.
///
/// The first replayed frame is delivered while authority is intact; the Worker is then
/// demoted with no trust event and nothing is ever published to the live receiver. Only
/// a replay-phase recheck can stop the remaining frames.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_safety_tick_revalidates_during_backfill() {
    let (state, worker_id) = test_state();
    let auth = owner(&state, &worker_id).await;
    let cursor = state.store.latest_seq().await.unwrap();

    let receiver = state.events_tx.subscribe();
    let backfill: Vec<HubEventEnvelope> = (cursor + 1..=cursor + 64)
        .map(|seq| HubEventEnvelope {
            seq,
            kind: "task.queued".into(),
            created_at_ms: 1,
            payload: serde_json::json!({ "taskId": "tsk_far" }),
        })
        .collect();
    let stream = event_stream(
        state.clone(),
        Some(auth),
        cursor,
        backfill,
        receiver,
        state.shutdown_signal(),
        // Already due: every replayed frame consults it.
        Duration::ZERO,
    );
    tokio::pin!(stream);

    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the replay delivers its first frame");
    assert!(
        first.is_some(),
        "the first replayed frame is delivered: {first:?}"
    );

    // Demote at the store: no trust event is published, so only the deadline can see it.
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
        .expect("the deadline must be checked during replay");
    assert!(
        ended.is_none(),
        "the replay stops instead of delivering the remaining frames"
    );
}

/// Two committed rows must both reach the stream even when the newer sequence is announced
/// first, as concurrent request handlers can publish out of commit order.
///
/// The durable log is the source of truth: a notification only says "re-read", so a
/// higher-sequence wakeup delivers the earlier committed row too. Dropping the lower
/// sequence would leave a permanent gap on the live stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_out_of_order_wakeup_still_emits_every_committed_row() {
    let (state, _) = test_state();
    // Both rows are already committed before the stream starts; only their notification
    // order is adversarial.
    let (_, events, _) = state
        .store
        .create_task(
            "created-queued".into(),
            task_definition("ordered"),
            None,
            10,
        )
        .await
        .unwrap();
    assert_eq!(events.len(), 2, "creation plus queueing commits two events");
    let cursor = events[0].seq.saturating_sub(1);

    let stream = event_stream(
        state.clone(),
        None,
        cursor,
        Vec::new(),
        state.events_tx.subscribe(),
        state.shutdown_signal(),
        Duration::from_secs(300),
    );
    tokio::pin!(stream);

    // Announce only the newer row first, as a handler that committed later can.
    state.publish_events([events[1].clone()]);
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the announced row reaches the stream")
        .expect("the stream stays open");
    let second = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the earlier committed row reaches the stream too")
        .expect("the stream stays open");
    assert_eq!(
        vec![first, second],
        events,
        "committed rows arrive in durable sequence order despite the wakeup order"
    );

    // A late announcement of the older row must not duplicate or reorder anything.
    state.publish_events([events[0].clone()]);
    let stale = tokio::time::timeout(Duration::from_millis(200), stream.next()).await;
    assert!(stale.is_err(), "a stale wakeup emits no further frame");
}

/// A row committed while an earlier batch is only partly delivered must reach the stream
/// without waiting for a second wakeup.
///
/// The stream starts replaying a two-row batch and delivers only its first frame. A new row
/// is then committed and its wakeup announced; the very next frame the stream produces must
/// be that row, with no second wakeup. The old loop consumed the wakeup inside the pending
/// `for` and never refreshed, so the new row waited for an unrelated commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_committed_during_partial_replay_is_delivered_without_another_wakeup() {
    let (state, _) = test_state();
    let (_, seed, _) = state
        .store
        .create_task("seed".into(), task_definition("seed"), None, 1)
        .await
        .unwrap();
    assert_eq!(seed.len(), 2, "the seed commits two rows");
    let cursor = seed[0].seq.saturating_sub(1);
    // The backfill is exactly the rows after `cursor`, as the Hub would read it.
    let backfill: Vec<_> = seed.clone();

    let stream = event_stream(
        state.clone(),
        None,
        cursor,
        backfill,
        state.events_tx.subscribe(),
        state.shutdown_signal(),
        Duration::from_secs(300),
    );
    tokio::pin!(stream);

    // Deliver the first backfill frame, leaving the second still pending.
    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the first backfill frame arrives")
        .expect("the stream stays open");
    assert_eq!(first.seq, seed[0].seq);

    // Commit a new row and announce it. The next frame must be the pending seed row and
    // then the new row — both from the wakeup's refresh, without another announcement.
    let (_, live, _) = state
        .store
        .create_task("live".into(), task_definition("live"), None, 2)
        .await
        .unwrap();
    state.publish_events(live.clone());

    let second = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the second seed row arrives")
        .expect("the stream stays open");
    assert_eq!(second.seq, seed[1].seq, "no committed row is skipped");
    let third = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the mid-replay row arrives without another wakeup")
        .expect("the stream stays open");
    assert_eq!(
        third.seq, live[0].seq,
        "the row committed during replay is delivered from the first wakeup"
    );
}

/// A credential change that revokes the stream, committed while an earlier batch is only
/// partly delivered, must end it before the next protected frame — with no further wakeup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revocation_committed_during_replay_ends_the_stream_before_the_next_frame() {
    let (state, _) = test_state();
    // An Admin CLI credential whose revocation this stream watches for.
    let (credential_id, token) = ("adm_stream_one", "stream-admin-token");
    state
        .store
        .seed_admin_credential(credential_id.into(), token.into(), 0)
        .await
        .unwrap();
    let auth = StreamAuth::Admin(auth::AdminCredential::Cli {
        credential_id: credential_id.into(),
        token: token.into(),
    });

    // Two committed rows to replay; deliver only the first before revoking.
    let (_, seed, _) = state
        .store
        .create_task("seed".into(), task_definition("seed"), None, 1)
        .await
        .unwrap();
    let cursor = seed[0].seq.saturating_sub(1);
    let backfill: Vec<_> = seed.clone();
    let receiver = state.events_tx.subscribe();
    let stream = event_stream(
        state.clone(),
        Some(auth),
        cursor,
        backfill,
        receiver,
        state.shutdown_signal(),
        Duration::from_secs(300),
    );
    tokio::pin!(stream);

    let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the first frame arrives")
        .expect("the stream stays open");
    assert_eq!(first.seq, seed[0].seq);

    // Revoke the credential, then announce it (and a later protected row) so the stream's
    // refresh reads the invalidation from the durable log while the seed row is still queued.
    state
        .store
        .revoke_admin_credential(credential_id.into(), None, 2)
        .await
        .unwrap();
    let (_, later, _) = state
        .store
        .create_task("later".into(), task_definition("later"), None, 3)
        .await
        .unwrap();
    state.publish_events(later.clone());

    // The stream must end before emitting the pending seed row or the later row.
    let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
        .await
        .expect("the revocation is observed mid-replay");
    assert!(
        ended.is_none(),
        "a revoked stream ends before another protected frame: {ended:?}"
    );
}

/// An Admin stream (no credential) ignores the periodic tick and keeps running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admin_stream_ignores_the_safety_tick() {
    let (state, _worker_id) = test_state();
    let cursor = state.store.latest_seq().await.unwrap();
    let stream = event_stream(
        state.clone(),
        None,
        cursor,
        Vec::new(),
        state.events_tx.subscribe(),
        state.shutdown_signal(),
        Duration::from_millis(20),
    );
    tokio::pin!(stream);
    let next = tokio::time::timeout(Duration::from_millis(150), stream.next()).await;
    assert!(next.is_err(), "an idle Admin stream never ends on the tick");
}

fn event(kind: &str, payload: serde_json::Value) -> HubEventEnvelope {
    HubEventEnvelope {
        seq: 1,
        kind: kind.to_string(),
        created_at_ms: 1,
        payload,
    }
}

/// Trust-event classification is tied to the store's exported event names, so renaming a
/// constant cannot silently leave a stream without revalidation.
#[test]
fn trust_events_are_classified_by_store_event_constants() {
    for kind in [
        EVENT_WORKER_REVOKED,
        EVENT_WORKER_ROTATED,
        EVENT_WORKER_PAIRED,
        EVENT_WORKER_APPROVED,
    ] {
        assert!(is_trust_event(&event(kind, serde_json::json!({}))));
    }
    assert!(is_trust_event(&event(
        EVENT_WORKER_UPDATED,
        serde_json::json!({ "changedFields": ["permissionTier"] })
    )));
    assert!(!is_trust_event(&event(
        EVENT_WORKER_UPDATED,
        serde_json::json!({ "changedFields": ["name"] })
    )));
    assert!(!is_trust_event(&event(
        "task.queued",
        serde_json::json!({})
    )));
}
