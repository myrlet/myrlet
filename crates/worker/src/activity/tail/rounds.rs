//! Immutable Round boundary collectors and per-Round tool-call metrics.

use protocol::TaskId;

use super::boundaries::RoundBoundaryUpdate;
use super::checkpoint::ActivityRoundCollector;
use super::{ActivityTailer, RoundToolMetrics};

impl ActivityTailer {
    /// Merge one immutable collector without ever revising an observed start or attribution.
    pub(super) fn merge_collector(&mut self, collector: ActivityRoundCollector) {
        if collector.round_number == 0 {
            return;
        }
        if self
            .task_id
            .as_ref()
            .is_some_and(|task_id| *task_id != collector.task_id)
        {
            return;
        }
        if let Some(existing) = self.round_collectors.iter_mut().find(|stored| {
            stored.round_number == collector.round_number && stored.task_id == collector.task_id
        }) {
            if existing.end_offset.is_none() {
                existing.end_offset = collector.end_offset;
            }
        } else {
            if self
                .untracked_tool_before
                .is_some_and(|before| collector.start_offset < before)
                || collector.start_offset < self.offset
            {
                self.incomplete_tool_rounds.insert(collector.round_number);
            }
            self.round_collectors.push(collector);
        }
    }

    pub(super) fn close_collector(&mut self, task_id: &TaskId, round_number: u32, end_offset: u64) {
        if self.task_id.as_ref().is_some_and(|bound| bound != task_id) {
            return;
        }
        if let Some(collector) = self.round_collectors.iter_mut().find(|collector| {
            collector.task_id == *task_id && collector.round_number == round_number
        }) {
            if collector.end_offset.is_none() {
                let closed_end = end_offset.max(collector.start_offset);
                collector.end_offset = Some(closed_end);
                if self.offset > closed_end {
                    self.incomplete_tool_rounds.insert(round_number);
                }
            }
        }
    }

    pub(super) fn sync_boundaries(&mut self) {
        if let Some(boundaries) = &self.shared_boundaries {
            let updates = boundaries.drain_updates();
            if !updates.is_empty() {
                for update in updates {
                    match update {
                        RoundBoundaryUpdate::Begin(collector) => self.merge_collector(collector),
                        RoundBoundaryUpdate::Settle {
                            task_id,
                            round_number,
                            end_offset,
                        } => self.close_collector(&task_id, round_number, end_offset),
                    }
                }
                self.round_collectors
                    .sort_by_key(|collector| (collector.start_offset, collector.round_number));
            }
        }
    }

    /// The immutable collector covering a line's observed end offset, bound to this Task.
    pub(super) fn round_at(&self, offset: u64) -> Option<u32> {
        self.round_collectors
            .iter()
            .rev()
            .find(|collector| {
                self.task_id
                    .as_ref()
                    .is_none_or(|task_id| *task_id == collector.task_id)
                    && collector.covers(offset)
            })
            .map(|collector| collector.round_number)
    }

    /// Tool-call metrics for every closed Round whose observed byte range has been fully
    /// parsed. A closed Round with no completed tool call reports an observed zero.
    pub fn settled_tool_metrics(&mut self) -> Vec<(u32, RoundToolMetrics)> {
        self.sync_boundaries();
        let mut out = Vec::new();
        for collector in &self.round_collectors {
            if self
                .task_id
                .as_ref()
                .is_some_and(|task_id| *task_id != collector.task_id)
            {
                continue;
            }
            let Some(end_offset) = collector.end_offset else {
                continue;
            };
            if self.offset < end_offset
                || self
                    .incomplete_tool_rounds
                    .contains(&collector.round_number)
            {
                continue;
            }
            out.push((
                collector.round_number,
                self.tool_metrics
                    .get(&collector.round_number)
                    .copied()
                    .unwrap_or_default(),
            ));
        }
        out.sort_by_key(|(round_number, _)| *round_number);
        out
    }

    /// Mark every Round whose observed byte range overlaps `[start, end)` as having
    /// incomplete tool observation (for example a record omitted for size).
    pub(super) fn mark_incomplete_span(&mut self, start: u64, end: u64) {
        let rounds: Vec<u32> = self
            .round_collectors
            .iter()
            .filter(|collector| {
                end > collector.start_offset
                    && collector.end_offset.is_none_or(|closed| start < closed)
            })
            .map(|collector| collector.round_number)
            .collect();
        self.incomplete_tool_rounds.extend(rounds);
    }

    /// Record a completed tool-call item against the immutable Round provenance assigned
    /// when its logical item was first observed. Unknown native duration contributes zero
    /// duration but still counts; provenance is never re-derived at completion time.
    pub(super) fn record_completed_tool(
        &mut self,
        round_number: u32,
        data: &protocol::ToolCallData,
    ) {
        let entry = self.tool_metrics.entry(round_number).or_default();
        entry.call_count = entry.call_count.saturating_add(1);
        if data.is_error == Some(true) {
            entry.error_count = entry.error_count.saturating_add(1);
        }
        if let Some(duration_ms) = data.duration_ms {
            entry.duration_ms = entry.duration_ms.saturating_add(duration_ms);
        }
    }
}
