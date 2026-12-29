//! Replay-ring boundaries, resync handoff, and concurrent ordering at the SSE boundary.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::common::*;

const PRODUCERS: u64 = 8;
const EVENTS_PER_PRODUCER: u64 = 8;

fn indexed_event(sequence: usize) -> protocol::HubEventEnvelope {
    protocol::HubEventEnvelope {
        kind: "task.updated".into(),
        created_at_ms: i64::try_from(sequence).unwrap(),
        payload: json!({ "sequence": sequence }),
    }
}

async fn next_event(stream: &mut SseStream) -> Value {
    stream
        .next(super::DELIVERY_BOUND)
        .await
        .unwrap_or_else(|outcome| panic!("stream ended before the next event: {outcome:?}"))
        .expect("the stream stayed open")
}

#[tokio::test]
async fn replay_ring_boundary_replays_exactly_or_requires_resync() {
    let hub = start().await;
    let retained = hub::REPLAY_CAPACITY;
    let latest = retained + 1;
    for sequence in 1..=latest {
        hub.state().publish_event(Some(indexed_event(sequence)));
    }
    let epoch = hub.state().events.epoch_id().to_owned();

    // With 2,001 positioned events and a 2,000-event ring, cursor 1 is the oldest valid
    // resume position: the stream must deliver exactly 2..=2001 in ascending order.
    let mut resumed =
        super::open_events_query(&hub, ADMIN, &format!("after_event=1&epoch={epoch}")).await;
    for expected in 2..=u64::try_from(latest).unwrap() {
        let event = next_event(&mut resumed).await;
        assert_eq!(event["eventSeq"], expected);
        assert_eq!(event["payload"]["sequence"], expected);
        assert_eq!(event["epochId"], epoch.as_str());
    }

    // A live publication continues seamlessly after the final replayed event.
    hub.state().publish_event(Some(indexed_event(latest + 1)));
    let live = next_event(&mut resumed).await;
    assert_eq!(live["eventSeq"], u64::try_from(latest + 1).unwrap());
    assert_eq!(live["payload"]["sequence"], latest + 1);
    assert_eq!(live["epochId"], epoch.as_str());

    // That publication evicted sequence 2, so cursor 1 is now outside the retained ring
    // and must receive one resyncRequired hint before continuing live.
    let mut stale = super::open_events_query(&hub, ADMIN, "after_event=1").await;
    let resync = next_event(&mut stale).await;
    assert_eq!(resync["kind"], "resyncRequired");
    assert_eq!(resync["eventSeq"], u64::try_from(latest + 1).unwrap());
    assert_eq!(resync["epochId"], epoch.as_str());
    assert_eq!(resync["payload"]["resyncRequired"], true);
    assert_eq!(resync["payload"]["reason"], "evicted");
    assert_eq!(resync["payload"]["requestedAfterEvent"], 1);
    assert_eq!(
        resync["payload"]["currentEventSeq"],
        u64::try_from(latest + 1).unwrap()
    );
    assert_eq!(resync["payload"]["earliestRetainedEventSeq"], 3);
    assert!(resync["payload"].get("requestedEpoch").is_none());

    hub.state().publish_event(Some(indexed_event(latest + 2)));
    let after_resync = next_event(&mut stale).await;
    assert_eq!(after_resync["eventSeq"], u64::try_from(latest + 2).unwrap());
    assert_eq!(after_resync["payload"]["sequence"], latest + 2);
    assert_eq!(after_resync["epochId"], epoch.as_str());
}

#[tokio::test]
async fn after_event_ahead_of_the_hub_emits_resync_required_and_continues_live() {
    let hub = start().await;
    for sequence in 1..=3 {
        hub.state().publish_event(Some(indexed_event(sequence)));
    }
    let epoch = hub.state().events.epoch_id().to_owned();

    let mut stream = super::open_events_query(&hub, ADMIN, "after_event=99").await;
    let resync = next_event(&mut stream).await;
    assert_eq!(resync["kind"], "resyncRequired");
    assert_eq!(resync["eventSeq"], 3);
    assert_eq!(resync["epochId"], epoch.as_str());
    assert_eq!(resync["payload"]["resyncRequired"], true);
    assert_eq!(resync["payload"]["reason"], "afterEventAhead");
    assert_eq!(resync["payload"]["requestedAfterEvent"], 99);
    assert_eq!(resync["payload"]["currentEventSeq"], 3);
    assert_eq!(resync["payload"]["earliestRetainedEventSeq"], 1);
    assert!(resync["payload"].get("requestedEpoch").is_none());

    hub.state().publish_event(Some(indexed_event(4)));
    let live = next_event(&mut stream).await;
    assert_eq!(live["eventSeq"], 4);
    assert_eq!(live["payload"]["sequence"], 4);
    assert_eq!(live["epochId"], epoch.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_broadcasts_preserve_monotonic_ids_in_live_and_replay_order() {
    let hub = start().await;
    let mut live = open_events(&hub, ADMIN).await;
    hub.state().publish_event(Some(indexed_event(1)));
    let marker = next_event(&mut live).await;
    let baseline = marker["eventSeq"].as_u64().expect("eventSeq");
    let epoch = marker["epochId"].as_str().expect("epochId").to_owned();

    let barrier = Arc::new(tokio::sync::Barrier::new(
        usize::try_from(PRODUCERS).unwrap(),
    ));
    let state = hub.state().clone();
    let mut producers = Vec::new();
    for producer in 0..PRODUCERS {
        let barrier = Arc::clone(&barrier);
        let state = state.clone();
        producers.push(tokio::spawn(async move {
            barrier.wait().await;
            for item in 0..EVENTS_PER_PRODUCER {
                state.publish_event(Some(protocol::HubEventEnvelope {
                    kind: "task.updated".into(),
                    created_at_ms: i64::try_from(producer * EVENTS_PER_PRODUCER + item).unwrap(),
                    payload: json!({ "producer": producer, "item": item }),
                }));
            }
        }));
    }
    for producer in producers {
        producer.await.expect("producer task completes");
    }

    let total_events = usize::try_from(PRODUCERS * EVENTS_PER_PRODUCER).unwrap();
    let total = u64::try_from(total_events).unwrap();
    let mut live_events = Vec::with_capacity(total_events);
    for _ in 0..total_events {
        live_events.push(next_event(&mut live).await);
    }
    let live_seqs: Vec<u64> = live_events
        .iter()
        .map(|event| event["eventSeq"].as_u64().expect("eventSeq"))
        .collect();
    assert_eq!(
        live_seqs,
        (baseline + 1..=baseline + total).collect::<Vec<_>>(),
        "concurrent broadcasts must keep contiguous ascending eventSeq values"
    );
    assert!(live_events
        .iter()
        .all(|event| event["epochId"] == epoch.as_str()));

    let mut observed = BTreeSet::new();
    for event in &live_events {
        let producer = event["payload"]["producer"].as_u64().expect("producer");
        let item = event["payload"]["item"].as_u64().expect("item");
        assert!(
            observed.insert((producer, item)),
            "duplicate event payload: producer {producer}, item {item}"
        );
    }
    assert_eq!(observed.len(), total_events);

    let mut replay = super::open_events_query(
        &hub,
        ADMIN,
        &format!("after_event={baseline}&epoch={epoch}"),
    )
    .await;
    let mut replayed = Vec::with_capacity(total_events);
    for _ in 0..total_events {
        replayed.push(next_event(&mut replay).await);
    }
    assert_eq!(
        replayed, live_events,
        "replay must reproduce the exact live broadcast order"
    );
}
