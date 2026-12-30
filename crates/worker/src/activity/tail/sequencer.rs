//! Sequence assignment, logical-item correlation, and completion finalization.

use super::checkpoint::MAX_CORRELATION_ENTRIES;
use super::payload::{mark_incomplete, merge_missing_payload};
use super::{ActivityBatch, ActivityTailer, ItemIdentity, OpenItem};
use crate::activity::{ActivityEvent, ActivityStatus};
use protocol::ActivityItem;

/// A completion arriving after a checkpoint restore can lack the parser's in-memory start
/// time. The open item kept its first-observation start timestamp; use it only when the
/// completion carries a strictly later native timestamp, so no false zero-duration is made.
fn fill_restored_tool_duration(previous_item: &ActivityItem, event: &mut ActivityEvent) {
    let (protocol::ActivityData::ToolCall(previous), protocol::ActivityData::ToolCall(current)) =
        (&previous_item.data, &mut event.data)
    else {
        return;
    };
    let _ = previous;
    if current.status != ActivityStatus::Completed || current.duration_ms.is_some() {
        return;
    }
    let Some(started_ms) = previous_item.timestamp_ms else {
        return;
    };
    let Some(completed_ms) = event.timestamp_ms else {
        return;
    };
    if completed_ms > started_ms {
        current.duration_ms = Some((completed_ms - started_ms) as u64);
    }
}

impl ActivityTailer {
    /// Re-emit every still-open item as `incomplete`, preserving its seq, payload, Round
    /// attribution and order. Restored open items carry the checkpointed payload, so this is
    /// the same finalization a non-restarted tailer produces.
    pub(super) fn finalize_open(&mut self, batch: &mut ActivityBatch) {
        let mut open = Vec::with_capacity(self.open.len());
        for (key, item) in std::mem::take(&mut self.open) {
            if item.item.source_id.is_some() && self.seq_by_key.contains_key(&key) {
                self.record_terminal(key);
            }
            open.push(item.item);
        }
        self.open_order.clear();
        open.sort_by_key(|item| item.seq);
        for mut item in open {
            mark_incomplete(&mut item);
            if let Some(existing) = batch.items.iter_mut().find(|stored| stored.seq == item.seq) {
                *existing = item;
            } else {
                let seq = item.seq;
                batch.items.push(item);
                batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
            }
        }
    }

    /// Assign `seq` values and update correlation state for parsed events.
    pub(super) fn assign(&mut self, events: Vec<(ActivityEvent, u64)>, batch: &mut ActivityBatch) {
        let mut positions: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
        for (mut event, offset) in events {
            if let Some(key) = event.key.as_deref() {
                // A late progress/start/completion observation must never reopen, duplicate,
                // or overwrite a key that already reached a terminal state (completed or
                // incomplete), including after a checkpoint restore.
                if self.terminal.contains(key) {
                    continue;
                }
                if event.status == Some(ActivityStatus::Running)
                    && self.seq_by_key.contains_key(key)
                    && !self.open.contains_key(key)
                {
                    continue;
                }
                if let Some(open) = self.open.get(key) {
                    fill_restored_tool_duration(&open.item, &mut event);
                    merge_missing_payload(&open.item.data, &mut event.data);
                    // A completion after restart keeps the logical item's first observed
                    // display timestamp; duration above still uses the completion timestamp.
                    if matches!(event.data, protocol::ActivityData::ToolCall(_))
                        && event.status == Some(ActivityStatus::Completed)
                    {
                        event.timestamp_ms = open.item.timestamp_ms.or(event.timestamp_ms);
                    }
                }
            }
            let identity = if let Some(identity) =
                event.key.as_ref().and_then(|key| self.seq_by_key.get(key))
            {
                *identity
            } else {
                let Some(seq) = self.take_seq() else {
                    tracing::warn!("activity sequence exhausted");
                    continue;
                };
                let identity = ItemIdentity {
                    seq,
                    round_number: self.round_at(offset),
                };
                if let Some(key) = &event.key {
                    self.seq_by_key.insert(key.clone(), identity);
                }
                identity
            };
            let seq = identity.seq;
            let round_number = identity.round_number;
            let key = event.key.clone();
            let status = event.status;
            let item = self.to_item(event, seq, round_number);
            self.track_open(key, status, &item);
            if let protocol::ActivityData::ToolCall(data) = &item.data {
                if data.status == ActivityStatus::Completed {
                    if let Some(round_number) = item.round_number {
                        self.record_completed_tool(round_number, data);
                    }
                }
            }
            match positions.get(&seq) {
                Some(index) => batch.items[*index] = item,
                None => {
                    positions.insert(seq, batch.items.len());
                    batch.items.push(item);
                }
            }
            batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
        }
    }

    fn track_open(
        &mut self,
        key: Option<String>,
        status: Option<ActivityStatus>,
        item: &ActivityItem,
    ) {
        let Some(key) = key else {
            // A keyless running item cannot be paired later; finalize it under a synthetic key
            // so an interrupted one-shot still becomes incomplete.
            if status == Some(ActivityStatus::Running) {
                self.record_open(format!("@seq:{}", item.seq), item.clone());
            }
            return;
        };
        match status {
            Some(ActivityStatus::Running) => {
                self.record_open(key, item.clone());
            }
            Some(ActivityStatus::Completed) | Some(ActivityStatus::Incomplete) => {
                self.close_open(&key);
                // Only native-ID correlations are stable across restarts. Positional fallback
                // keys (such as Pi messages without a native id) can legitimately repeat.
                if item.source_id.is_some() && self.seq_by_key.contains_key(&key) {
                    self.record_terminal(key);
                }
            }
            None => {}
        }
    }

    fn record_open(&mut self, key: String, item: ActivityItem) {
        if let Some(open) = self.open.get_mut(&key) {
            open.item = item;
            return;
        }
        self.open_order.insert(item.seq, key.clone());
        self.open.insert(key, OpenItem { item });
        while self.open.len() > MAX_CORRELATION_ENTRIES {
            let Some((_, evicted)) = self.open_order.pop_first() else {
                break;
            };
            self.open.remove(&evicted);
            self.seq_by_key.remove(&evicted);
            self.omitted_pending_correlations = self.omitted_pending_correlations.saturating_add(1);
        }
    }

    fn close_open(&mut self, key: &str) {
        if let Some(open) = self.open.remove(key) {
            self.open_order.remove(&open.item.seq);
        }
    }

    fn record_terminal(&mut self, key: String) {
        if !self.terminal.insert(key.clone()) {
            return;
        }
        self.terminal_order.push_back(key);
        while self.terminal_order.len() > MAX_CORRELATION_ENTRIES {
            let Some(evicted) = self.terminal_order.pop_front() else {
                break;
            };
            self.terminal.remove(&evicted);
            self.seq_by_key.remove(&evicted);
            self.omitted_terminal_correlations =
                self.omitted_terminal_correlations.saturating_add(1);
        }
    }

    /// Convert a parsed event and its assigned sequence into the canonical wire item, with
    /// the optional Round attribution bound for its logical identity.
    fn to_item(&self, event: ActivityEvent, seq: u64, round_number: Option<u32>) -> ActivityItem {
        let parent_seq = event
            .parent_key
            .as_ref()
            .and_then(|key| self.seq_by_key.get(key).map(|identity| identity.seq));
        ActivityItem {
            seq,
            data: event.data,
            round_number,
            source_type: event.source_type,
            source_subtype: event.source_subtype,
            source_id: event.source_id,
            parent_seq,
            timestamp_ms: event.timestamp_ms,
            received_at_ms: None,
        }
    }
}
