//! Monotonic Hub event stream with a bounded in-memory replay ring.
//!
//! Every published invalidation receives a process-monotonic `eventSeq` and the Hub's
//! opaque `epochId`, is retained in the bounded replay ring, and is forwarded to live
//! subscribers through the bounded broadcast channel. Its canonical JSON encoding is
//! produced once with the positioned event and shared by every live and replay reader. A
//! client that knows the last sequence it observed can resume `(eventSeq, latest]` from the
//! ring and then continue live without duplicates; a cursor outside the retained window or
//! an old epoch receives one explicit `resyncRequired` hint instead.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use protocol::{HubEventEnvelope, HubStreamEvent, EVENT_RESYNC_REQUIRED};
use tokio::sync::broadcast;

/// Bound on the live broadcast backlog per subscriber before it must reconnect.
///
/// A lagging live subscriber disconnects as before; resuming with `after_event` can recover
/// from the larger replay ring instead.
pub const LIVE_CAPACITY: usize = 128;

/// Number of recent positioned events retained for `after_event` replay.
pub const REPLAY_CAPACITY: usize = 2_000;

/// One positioned event and its canonical JSON encoding, shared by every reader.
pub struct PublishedEvent {
    event: HubStreamEvent,
    wire_json: Option<String>,
}

impl PublishedEvent {
    fn new(event: HubStreamEvent) -> Self {
        let wire_json = serde_json::to_string(&event).ok();
        Self { event, wire_json }
    }

    /// The positioned event.
    pub fn event(&self) -> &HubStreamEvent {
        &self.event
    }

    /// Canonical JSON for this positioned event, encoded once when it was published.
    pub fn wire_json(&self) -> Option<&str> {
        self.wire_json.as_deref()
    }
}

/// The replay frames and live receiver resolved for one resumable subscription.
pub struct EventSubscription {
    pub receiver: broadcast::Receiver<Arc<PublishedEvent>>,
    pub initial: Vec<Arc<PublishedEvent>>,
    /// Latest sequence reflected by `initial`; live frames at or below it are duplicates.
    pub cursor: u64,
}

/// Events recovered from the ring after a live subscription fell behind.
pub enum CatchUp {
    Events(Vec<Arc<PublishedEvent>>),
    Resync(Arc<PublishedEvent>),
}

/// Hub-wide event fan-out with a bounded replay ring.
pub struct EventBroadcaster {
    epoch_id: String,
    ring: Mutex<Ring>,
    live: broadcast::Sender<Arc<PublishedEvent>>,
}

struct Ring {
    next_seq: u64,
    events: VecDeque<Arc<PublishedEvent>>,
}

impl EventBroadcaster {
    /// Create one broadcaster with a fresh process epoch.
    pub fn new() -> Self {
        let (live, _) = broadcast::channel(LIVE_CAPACITY);
        Self {
            epoch_id: uuid::Uuid::new_v4().simple().to_string(),
            ring: Mutex::new(Ring {
                next_seq: 1,
                events: VecDeque::with_capacity(REPLAY_CAPACITY),
            }),
            live,
        }
    }

    /// Opaque identifier for this Hub process epoch.
    pub fn epoch_id(&self) -> &str {
        &self.epoch_id
    }

    #[cfg(test)]
    pub(crate) fn live_receiver_count(&self) -> usize {
        self.live.receiver_count()
    }

    /// Subscribe to live events from the current point, with no replay.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<PublishedEvent>> {
        self.live.subscribe()
    }

    /// Position and broadcast one committed invalidation.
    pub fn publish(&self, event: HubEventEnvelope) {
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let event_seq = ring.next_seq;
        let Some(next_seq) = event_seq.checked_add(1) else {
            tracing::error!("Hub event sequence exhausted");
            return;
        };
        ring.next_seq = next_seq;
        let stream_event = Arc::new(PublishedEvent::new(HubStreamEvent::new(
            event,
            event_seq,
            self.epoch_id.clone(),
        )));
        if ring.events.len() == REPLAY_CAPACITY {
            ring.events.pop_front();
        }
        ring.events.push_back(Arc::clone(&stream_event));
        // Send under the ring lock so every subscriber observes broadcast order equal to seq order.
        let _ = self.live.send(stream_event);
    }

    /// Subscribe and resolve replay for `after_event` (optionally within `epoch`).
    pub fn resume(&self, after_event: u64, epoch: Option<&str>) -> EventSubscription {
        let receiver = self.live.subscribe();
        let ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let latest = ring.latest();
        let oldest = ring.events.front().map(|event| event.event().event_seq);
        let reason = if epoch.is_some_and(|epoch| epoch != self.epoch_id) {
            Some("epochMismatch")
        } else if after_event > latest {
            Some("afterEventAhead")
        } else if after_event < latest {
            let first_needed = after_event + 1;
            match oldest {
                Some(oldest) if first_needed >= oldest => None,
                _ => Some("evicted"),
            }
        } else {
            None
        };
        let initial = match reason {
            Some(reason) => vec![self.resync_event(reason, after_event, epoch, latest, oldest)],
            None => ring.retained_after(after_event),
        };
        EventSubscription {
            receiver,
            initial,
            cursor: latest,
        }
    }

    /// Recover events after `cursor` from the ring, or produce a resync hint when evicted.
    pub fn catch_up(&self, cursor: u64) -> CatchUp {
        let ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let latest = ring.latest();
        if cursor == latest {
            return CatchUp::Events(Vec::new());
        }
        let oldest = ring.events.front().map(|event| event.event().event_seq);
        let unavailable = if cursor > latest {
            true
        } else {
            let first_needed = cursor + 1;
            oldest.is_none_or(|oldest| first_needed < oldest)
        };
        if unavailable {
            let reason = if cursor > latest {
                "afterEventAhead"
            } else {
                "evicted"
            };
            return CatchUp::Resync(self.resync_event(reason, cursor, None, latest, oldest));
        }
        CatchUp::Events(ring.retained_after(cursor))
    }

    fn resync_event(
        &self,
        reason: &str,
        requested_after_event: u64,
        requested_epoch: Option<&str>,
        latest: u64,
        oldest: Option<u64>,
    ) -> Arc<PublishedEvent> {
        let mut payload = serde_json::json!({
            "resyncRequired": true,
            "reason": reason,
            "requestedAfterEvent": requested_after_event,
            "currentEventSeq": latest,
        });
        if let Some(oldest) = oldest {
            payload["earliestRetainedEventSeq"] = serde_json::json!(oldest);
        }
        if let Some(epoch) = requested_epoch {
            payload["requestedEpoch"] = serde_json::json!(epoch);
        }
        Arc::new(PublishedEvent::new(HubStreamEvent::new(
            HubEventEnvelope {
                kind: EVENT_RESYNC_REQUIRED.to_owned(),
                created_at_ms: protocol::now_ms(),
                payload,
            },
            latest,
            self.epoch_id.clone(),
        )))
    }
}

impl Default for EventBroadcaster {
    fn default() -> Self {
        Self::new()
    }
}

impl Ring {
    /// Validated cursors select a contiguous suffix of at most REPLAY_CAPACITY events.
    fn retained_after(&self, cursor: u64) -> Vec<Arc<PublishedEvent>> {
        let count = (self.latest() - cursor) as usize;
        self.events
            .range(self.events.len() - count..)
            .cloned()
            .collect()
    }

    fn latest(&self) -> u64 {
        self.next_seq.saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str) -> HubEventEnvelope {
        HubEventEnvelope {
            kind: kind.to_owned(),
            created_at_ms: 1,
            payload: serde_json::json!({}),
        }
    }

    #[test]
    fn live_and_replay_share_the_same_event_after_ring_wrap() {
        let broadcaster = EventBroadcaster::new();
        for _ in 0..REPLAY_CAPACITY {
            broadcaster.publish(event("task.updated"));
        }
        let mut first = broadcaster.subscribe();
        let mut second = broadcaster.subscribe();
        broadcaster.publish(event("task.lifecycle"));
        let live = first.try_recv().unwrap();
        let second = second.try_recv().unwrap();
        assert!(Arc::ptr_eq(&live, &second));
        let expected_json = serde_json::to_string(live.event()).unwrap();
        assert_eq!(live.wire_json(), Some(expected_json.as_str()));
        assert_eq!(second.wire_json(), Some(expected_json.as_str()));
        let cursor = live.event().event_seq - 1;
        let replay = broadcaster.resume(cursor, None);
        assert_eq!(replay.initial.len(), 1);
        assert!(Arc::ptr_eq(&live, &replay.initial[0]));
        assert!(std::ptr::eq(
            live.wire_json().unwrap(),
            replay.initial[0].wire_json().unwrap()
        ));
        let CatchUp::Events(events) = broadcaster.catch_up(cursor) else {
            panic!("latest event should be retained");
        };
        assert_eq!(events.len(), 1);
        assert!(Arc::ptr_eq(&live, &events[0]));
        assert!(broadcaster
            .resume(live.event().event_seq, None)
            .initial
            .is_empty());
    }

    #[test]
    fn replay_is_ordered_and_excludes_the_cursor_event() {
        let broadcaster = EventBroadcaster::new();
        for seq in 1..=5 {
            broadcaster.publish(event(&format!("event.{seq}")));
        }
        let subscription = broadcaster.resume(2, Some(broadcaster.epoch_id()));
        let seqs: Vec<u64> = subscription
            .initial
            .iter()
            .map(|event| event.event().event_seq)
            .collect();
        assert_eq!(seqs, vec![3, 4, 5]);
        assert_eq!(subscription.cursor, 5);
        assert!(subscription
            .initial
            .iter()
            .all(|event| event.event().epoch_id == broadcaster.epoch_id()));
    }

    #[test]
    fn evicted_cursor_and_mismatched_epoch_require_resync() {
        let broadcaster = EventBroadcaster::new();
        for _ in 0..REPLAY_CAPACITY + 1 {
            broadcaster.publish(event("task.updated"));
        }
        let evicted = broadcaster.resume(0, None);
        assert_eq!(evicted.initial.len(), 1);
        assert_eq!(evicted.initial[0].event().kind, EVENT_RESYNC_REQUIRED);
        assert_eq!(evicted.initial[0].event().payload["reason"], "evicted");
        assert_eq!(
            evicted.initial[0].event().event_seq,
            REPLAY_CAPACITY as u64 + 1
        );

        let epoch = broadcaster.resume(0, Some("some-other-epoch"));
        assert_eq!(epoch.initial.len(), 1);
        assert_eq!(epoch.initial[0].event().kind, EVENT_RESYNC_REQUIRED);
        assert_eq!(epoch.initial[0].event().payload["reason"], "epochMismatch");

        let retained = broadcaster.resume(1, None);
        assert!(!retained.initial.is_empty());
        assert_eq!(retained.initial.first().unwrap().event().event_seq, 2);
        assert_eq!(retained.initial.len(), REPLAY_CAPACITY);
        assert_eq!(retained.cursor, REPLAY_CAPACITY as u64 + 1);

        match broadcaster.catch_up(0) {
            CatchUp::Resync(event) => {
                assert_eq!(event.event().kind, EVENT_RESYNC_REQUIRED);
                assert_eq!(event.event().payload["reason"], "evicted");
            }
            CatchUp::Events(_) => panic!("an evicted cursor must require resync"),
        }
    }
}
