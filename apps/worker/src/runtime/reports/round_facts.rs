//! Per-Round Result, Usage, and tool-metric upload with independent pending intents.

use std::sync::Arc;

use protocol::TaskId;

use super::super::blocking;
use super::super::RuntimeCore;

impl RuntimeCore {
    /// Copy finished per-Round tool metrics from Activity into the durable local Round so
    /// they travel with the Round Result/Usage report. Activity remains best-effort: an
    /// abandoned observation simply leaves the metrics unknown.
    pub(super) async fn sync_round_tool_metrics(&self, task_id: &TaskId) {
        let Some(entry) = self.registry.get(task_id) else {
            return;
        };
        let metrics = entry
            .with_activity(|tracker| tracker.settled_tool_metrics())
            .unwrap_or_default();
        if metrics.is_empty() {
            return;
        }
        let now_ms = crate::now_ms();
        let result =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                for (number, raw) in metrics {
                    let Some(round) = record
                        .rounds
                        .iter_mut()
                        .find(|round| round.number == number)
                    else {
                        continue;
                    };
                    let Some(ended_at_ms) = round.ended_at_ms else {
                        continue;
                    };
                    let round_duration_ms =
                        u64::try_from(ended_at_ms.saturating_sub(round.started_at_ms)).unwrap_or(0);
                    let clamped = raw.clamp_duration_to(round_duration_ms);
                    let reported = (
                        Some(clamped.duration_ms),
                        Some(clamped.call_count),
                        Some(clamped.error_count),
                    );
                    let stored = (
                        round.tool_duration_ms,
                        round.tool_call_count,
                        round.tool_error_count,
                    );
                    if reported == stored {
                        continue;
                    }
                    round.tool_duration_ms = reported.0;
                    round.tool_call_count = reported.1;
                    round.tool_error_count = reported.2;
                    round.tool_observed_at_ms = Some(
                        round
                            .tool_observed_at_ms
                            .map_or(now_ms, |previous| now_ms.max(previous.saturating_add(1))),
                    );
                    round.tool_pending = true;
                }
            })
            .await;
        if let Err(error) = result {
            tracing::warn!(%task_id, %error, "Round tool metrics were not saved");
        }
    }

    /// Post pending Round Result text, Usage and tool metrics. A failure leaves the intent
    /// and does not affect lifecycle reporting.
    pub(super) async fn flush_round_facts(&self, task_id: &TaskId, connection_id: &str) {
        self.sync_round_tool_metrics(task_id).await;
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        for round in record.rounds.clone() {
            if !round.result_pending && !round.usage_pending && !round.tool_pending {
                continue;
            }
            let observed_at_ms = round
                .tool_pending
                .then_some(round.tool_observed_at_ms)
                .flatten()
                .unwrap_or_else(|| round.ended_at_ms.unwrap_or_else(crate::now_ms));
            let report = protocol::RoundResultReport {
                observed_at_ms,
                text: round
                    .result_pending
                    .then(|| round.result_text.clone())
                    .flatten(),
                usage: round.usage_pending.then_some(round.usage).flatten(),
                tool_duration_ms: round
                    .tool_pending
                    .then_some(round.tool_duration_ms)
                    .flatten(),
                tool_call_count: round
                    .tool_pending
                    .then_some(round.tool_call_count)
                    .flatten(),
                tool_error_count: round
                    .tool_pending
                    .then_some(round.tool_error_count)
                    .flatten(),
            };
            let number = round.number;
            match self
                .reporter
                .post_round_result(Some(connection_id), task_id, number, &report)
                .await
            {
                Ok(_) => {
                    let _ = blocking::update_record(
                        self.store.clone(),
                        task_id.clone(),
                        move |record| {
                            if let Some(stored) =
                                record.rounds.iter_mut().find(|item| item.number == number)
                            {
                                if report.text.is_some() {
                                    stored.result_pending = false;
                                }
                                if report.usage.is_some() {
                                    stored.usage_pending = false;
                                }
                                if report.tool_duration_ms.is_some() {
                                    stored.tool_pending = false;
                                }
                            }
                        },
                    )
                    .await;
                }
                Err(error) => {
                    tracing::debug!(%task_id, number, %error, "round facts were not acknowledged");
                }
            }
        }
    }
}
