//! Ordered durable lifecycle report queue.

use protocol::{LifecycleEvent, LifecycleReport};
use serde::{Deserialize, Serialize};

/// Reports are numbered inside the same local write that records the observed facts.
/// A lost ACK leaves the exact report at the head for replay on the next connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleQueue {
    /// Native execution correlation survives lifecycle ACKs and shim re-adoption.
    #[serde(
        default,
        skip_serializing_if = "crate::harness::recent::Recent::is_empty"
    )]
    pub(crate) recent: crate::harness::recent::Recent,
    next_seq: u64,
    pub(super) pending: std::collections::VecDeque<LifecycleReport>,
    /// Historical lifecycle fact, not a control request. ACK removes the report but cannot
    /// undo the announced transition or allow a later Idle settlement.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) closing_announced: bool,
    /// A rejected startup is positive evidence of no turn, not a missing Begin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) startup_rejected: bool,
}

impl Default for LifecycleQueue {
    fn default() -> Self {
        Self {
            recent: Default::default(),
            next_seq: 1,
            pending: Default::default(),
            closing_announced: false,
            startup_rejected: false,
        }
    }
}

impl LifecycleQueue {
    pub fn enqueue(&mut self, event: LifecycleEvent, observed_at_ms: i64) {
        let seq = self.next_seq;
        let Some(next_seq) = seq.checked_add(1) else {
            tracing::error!("lifecycle sequence exhausted");
            return;
        };
        self.next_seq = next_seq;
        match event {
            LifecycleEvent::Closing => self.closing_announced = true,
            LifecycleEvent::Rejected { request_id: None } => self.startup_rejected = true,
            LifecycleEvent::Begin { .. } => self.startup_rejected = false,
            _ => {}
        }
        self.pending.push_back(LifecycleReport {
            seq,
            observed_at_ms,
            event,
        });
    }

    /// Put `event` immediately before an unsent trailing Finish, keeping `seq` contiguous.
    ///
    /// Returns whether Finish was the tail. Callers use this when handling ended before the
    /// open Round was settled.
    pub fn enqueue_before_trailing_finish(
        &mut self,
        event: LifecycleEvent,
        observed_at_ms: i64,
    ) -> bool {
        if self.sequence_exhausted() {
            return false;
        }
        let Some(finish) = self
            .pending
            .pop_back_if(|report| matches!(report.event, LifecycleEvent::Finish))
        else {
            return false;
        };
        self.next_seq = finish.seq;
        self.enqueue(event, observed_at_ms);
        self.enqueue(LifecycleEvent::Finish, finish.observed_at_ms);
        true
    }

    pub(crate) fn sequence_exhausted(&self) -> bool {
        self.next_seq == u64::MAX
    }

    pub fn head(&self) -> Option<&LifecycleReport> {
        self.pending.front()
    }

    /// An out-of-order receipt cannot consume a different report.
    pub fn acknowledge(&mut self, seq: u64) -> Option<LifecycleEvent> {
        if self.head()?.seq != seq {
            return None;
        }
        self.pending.pop_front().map(|report| report.event)
    }

    pub(crate) fn pending_round_start(&self, next_round: u32) -> Option<&str> {
        self.recent.pending_round_start(next_round)
    }

    pub fn consume_round_start(&mut self, request_id: &str) {
        self.recent.consume_round_start(request_id);
    }
}
