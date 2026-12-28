//! Settled-round baseline arming and pending verification.

use std::collections::HashMap;

use tokio::time::Instant;

use client::Client;
use protocol::{SnapshotTaskSummary, TaskId};

use super::super::{is_not_found, runtime};
use crate::output::WatchTerminal;
use crate::CliError;

enum RoundCheck {
    NewSettlement,
    OldSettlement,
    Retry,
    TimedOut,
}

async fn check_round_after_watermark(
    client: &Client,
    task_id: &TaskId,
    number: u32,
    watermark: i64,
    deadline: Option<Instant>,
) -> Result<RoundCheck, CliError> {
    let end = super::super::poll_end(deadline);
    match tokio::time::timeout_at(end, client.round(task_id, number)).await {
        Ok(Ok(detail)) => Ok(
            if detail
                .summary
                .settled_received_at_ms
                .is_some_and(|received_at_ms| received_at_ms >= watermark)
            {
                RoundCheck::NewSettlement
            } else {
                RoundCheck::OldSettlement
            },
        ),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(RoundCheck::Retry),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Ok(RoundCheck::TimedOut)
            } else {
                Ok(RoundCheck::Retry)
            }
        }
    }
}

/// Arm the settled-round baseline against the wait's Hub-time watermark.
///
/// A Task on a later fleet page can settle between wait start and its first page read.
/// Its summary then already carries the incremented count; if its Hub settlement receipt is
/// at or after the watermark, confirm the latest settled Round's Hub receipt before deciding
/// whether that settlement happened after the wait began. Unverified counts stay baselined
/// and are tracked in `pending` for a later exact Round check instead of being forgotten.
pub(in super::super) async fn arm_settled_baseline(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    watermark: i64,
    baseline: &mut HashMap<TaskId, u32>,
    pending: &mut HashMap<TaskId, u32>,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let mut matched = Vec::new();
    for task in tasks {
        let settled = task.rounds.settled;
        baseline.insert(task.id.clone(), settled);
        if settled == 0
            || !task
                .rounds
                .settled_received_at_ms
                .is_some_and(|received_at_ms| received_at_ms >= watermark)
        {
            continue;
        }
        match check_round_after_watermark(client, &task.id, settled, watermark, deadline).await? {
            RoundCheck::NewSettlement => {
                matched.push(WatchTerminal::round(task.id.to_string(), settled))
            }
            RoundCheck::OldSettlement => {}
            RoundCheck::Retry => {
                pending.insert(task.id.clone(), settled);
            }
            RoundCheck::TimedOut => {
                if !matched.is_empty() {
                    return Ok(matched);
                }
                return Err(CliError::Timeout);
            }
        }
    }
    Ok(matched)
}

/// Re-check baselined Tasks whose watermark comparison failed transiently earlier.
pub(in super::super) async fn verify_pending_baseline(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    watermark: i64,
    pending: &mut HashMap<TaskId, u32>,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let mut matched = Vec::new();
    for task in tasks {
        let Some(settled) = pending.get(&task.id).copied() else {
            continue;
        };
        if task.rounds.settled != settled {
            pending.remove(&task.id);
            continue;
        }
        match check_round_after_watermark(client, &task.id, settled, watermark, deadline).await? {
            RoundCheck::NewSettlement => {
                pending.remove(&task.id);
                matched.push(WatchTerminal::round(task.id.to_string(), settled));
            }
            RoundCheck::OldSettlement => {
                pending.remove(&task.id);
            }
            RoundCheck::Retry => {}
            RoundCheck::TimedOut => {
                if !matched.is_empty() {
                    return Ok(matched);
                }
                return Err(CliError::Timeout);
            }
        }
    }
    Ok(matched)
}
