//! Claim, Round opening, and ordered lifecycle settlement over direct Hub HTTP.

use execution::{LocalRound, LocalTaskRecord, TaskStore};
use protocol::{
    ensure_private_dir, settle_lifecycle_events, ClaimRequest, LifecycleEvent, LifecycleReceipt,
    SettleOutcomeKind, TaskId, TaskStatus,
};
use worker_sdk::reporting::HubReporter;

use super::super::Env;
use super::setup::{local_record, open_store, report_error, setup_locked};
use crate::CliError;

/// Lifecycle outcome requested by `myrlet finish`, `myrlet fail`, or `settle --idle`.
pub(crate) enum SettleOutcome {
    Idle,
    Finished,
    Failed { diagnostic: Option<String> },
}

impl SettleOutcome {
    pub(crate) fn from_parts(kind: SettleOutcomeKind, diagnostic: Option<String>) -> Self {
        match kind {
            SettleOutcomeKind::Idle => Self::Idle,
            SettleOutcomeKind::Finished => Self::Finished,
            SettleOutcomeKind::Failed => Self::Failed { diagnostic },
        }
    }
}

async fn flush_lifecycle(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<Vec<LifecycleReceipt>, CliError> {
    let mut receipts = Vec::new();
    loop {
        let record = local_record(store, task_id)?;
        // The resident Worker can stop while its shim survives. The lock serializes
        // writers, but only Pull registers a start without a process identity. Never
        // replay even a pending report for a resident or an uncertain launch.
        if record.started_at_ms.is_none()
            || record.execution_ref.is_some()
            || record.shim_socket.is_some()
            || record.shim_pid.is_some()
        {
            return Err(CliError::Runtime(format!(
                "Task {task_id} is not a Pull execution; restart the resident Worker"
            )));
        }
        let Some(report) = record.lifecycle.head().cloned() else {
            break;
        };
        let receipt = reporter
            .post_lifecycle(None, task_id, &report)
            .await
            .map_err(report_error)?;
        if receipt.task_id != *task_id || receipt.seq != report.seq {
            return Err(CliError::Runtime("unexpected lifecycle receipt".to_owned()));
        }
        store
            .update(task_id, |record| {
                if record.lifecycle.head().map(|head| head.seq) == Some(receipt.seq) {
                    record.lifecycle.acknowledge(receipt.seq);
                    if let LifecycleEvent::Settle { round_number, .. } = &report.event {
                        if let Some(round) = record
                            .rounds
                            .iter_mut()
                            .find(|round| round.number == *round_number)
                        {
                            round.ended_at_ms = Some(report.observed_at_ms);
                        }
                    }
                    if matches!(report.event, LifecycleEvent::Finish) {
                        record.mark_finish_acked();
                        record.terminal_at_ms.get_or_insert_with(protocol::now_ms);
                    }
                }
            })
            .map_err(|error| CliError::Runtime(error.to_string()))?;
        receipts.push(receipt);
    }
    Ok(receipts)
}

async fn claimed_task(
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<protocol::TaskRecord, CliError> {
    reporter
        .get_task(task_id)
        .await
        .map_err(report_error)?
        .ok_or_else(|| CliError::Runtime(format!("Hub no longer exposes Task {task_id}")))
}

/// Recover the exact queue before opening the initial Round. An idle Task also has no
/// open Round, but its original Begin and Settle must never be recreated.
async fn begin_round(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<Option<u32>, CliError> {
    flush_lifecycle(store, reporter, task_id).await?;
    let record = local_record(store, task_id)?;
    if record.lifecycle_concluded() {
        return Err(CliError::Runtime("the claim has already ended".to_owned()));
    }
    if !record.rounds.is_empty() || record.lifecycle != execution::LifecycleQueue::default() {
        return Ok(record.open_round().map(|round| round.number));
    }
    // A fresh local record can also be a replay of a claim advanced by Remote MCP.
    // Never invent a missing sequence or send a second Begin to the Hub.
    let task = claimed_task(reporter, task_id).await?;
    if task.status != TaskStatus::Starting || task.rounds.observed != 0 {
        return Err(CliError::Runtime(
            "the Hub claim has advanced without a matching local lifecycle".to_owned(),
        ));
    }
    let now = protocol::now_ms();
    store
        .update(task_id, |record| {
            record.rounds.push(LocalRound::new(1, now));
            record.lifecycle.enqueue(
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                now,
            );
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    flush_lifecycle(store, reporter, task_id).await?;
    Ok(Some(1))
}

/// Claim one Task and return the currently open Round for the CLI's runtime facts.
pub(crate) async fn claim(
    env: &Env<'_>,
    args: ClaimRequest,
) -> Result<Option<(protocol::ClaimTaskResponse, Option<u32>)>, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let reporter = endpoint.reporter();
    let response = match args.explicit() {
        Some(request) => Some(reporter.claim(None, &request).await.map_err(report_error)?),
        None => {
            let request = args.next();
            reporter
                .claim_next(None, &request)
                .await
                .map_err(report_error)?
        }
    };
    let Some(response) = response else {
        return Ok(None);
    };
    let store = open_store(&home)?;
    ensure_private_dir(&home.worker_tasks_dir())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let task_dir = home.worker_task_dir(&response.task_id);
    ensure_private_dir(&task_dir).map_err(|error| CliError::Runtime(error.to_string()))?;
    let mut record = LocalTaskRecord::new(
        response.task_id.clone(),
        response.slot_id.clone(),
        response.executor_kind,
        task_dir,
    );
    record.claim_context_snapshot = Some(response.context.clone());
    record.task_definition = Some(response.task.clone());
    record.started_at_ms = Some(protocol::now_ms());
    store
        .register_if_absent(record)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let round = begin_round(&store, &reporter, &response.task_id).await?;
    Ok(Some((response, round)))
}

/// Apply one ordered lifecycle outcome directly.
pub(crate) async fn settle(
    env: &Env<'_>,
    task_id: &TaskId,
    outcome: SettleOutcome,
    round_override: Option<u32>,
) -> Result<Vec<LifecycleReceipt>, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let reporter = endpoint.reporter();
    // A previous process may have lost the ACK for any prefix of the same operation.
    // Replay the exact durable queue and only then decide what (if anything) remains.
    let mut receipts = flush_lifecycle(&store, &reporter, task_id).await?;
    let record = local_record(&store, task_id)?;
    let (kind, diagnostic) = match outcome {
        SettleOutcome::Idle => (SettleOutcomeKind::Idle, None),
        SettleOutcome::Finished => (SettleOutcomeKind::Finished, None),
        SettleOutcome::Failed { diagnostic } => (SettleOutcomeKind::Failed, diagnostic),
    };
    let open_round = record.open_round().map(|round| round.number);
    if let Some(requested) = round_override {
        if record.rounds.last().map(|round| round.number) != Some(requested) {
            return Err(CliError::Runtime(format!("unexpected Round {requested}")));
        }
    }
    let task = claimed_task(&reporter, task_id).await?;
    if task.rounds.current != open_round
        || task.rounds.observed != record.rounds.last().map_or(0, |round| round.number)
    {
        return Err(CliError::Runtime(
            "the local Round differs from the Hub".to_owned(),
        ));
    }
    if record.finish_acked() || task.claim_released_at_ms.is_some() {
        return match (kind, task.status) {
            (SettleOutcomeKind::Finished, TaskStatus::Finished)
            | (SettleOutcomeKind::Failed, TaskStatus::Failed) => Ok(receipts),
            _ => Err(CliError::Runtime("the claim is not active".to_owned())),
        };
    }
    if open_round.is_some()
        && task.status == TaskStatus::Closing
        && kind != SettleOutcomeKind::Failed
    {
        return Err(CliError::Runtime(
            "cannot settle a closing Round idle".to_owned(),
        ));
    }
    if open_round.is_none() && !record.rounds.is_empty() {
        match kind {
            SettleOutcomeKind::Idle
                if matches!(task.status, TaskStatus::Idle | TaskStatus::Closing) =>
            {
                return Ok(receipts);
            }
            SettleOutcomeKind::Failed if task.status != TaskStatus::Failed => {
                return Err(CliError::Runtime("cannot fail a settled Round".to_owned()));
            }
            SettleOutcomeKind::Finished if round_override.is_some() => {
                return Err(CliError::Runtime(
                    "the requested Round has already settled".to_owned(),
                ));
            }
            _ => {}
        }
    }
    let events = settle_lifecycle_events(kind, open_round, Some(task.status), diagnostic)
        .map_err(|error| CliError::Runtime(error.to_owned()))?;
    if let Some(LifecycleEvent::Terminated { diagnostic }) = events.first() {
        if diagnostic.len() > protocol::MAX_FAILURE_DIAGNOSTIC_BYTES {
            return Err(CliError::Usage(
                "failure diagnostic exceeds 2 KiB".to_owned(),
            ));
        }
    }
    // Publish the entire plan in one task.json replacement: a crash cannot lose Finish
    // between persisting a terminated settlement and its required claim release.
    let now = protocol::now_ms();
    store
        .update(task_id, |record| {
            for event in events {
                if matches!(event, LifecycleEvent::Finish) {
                    record.mark_finish_pending_at(now);
                }
                record.lifecycle.enqueue(event, now);
            }
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    receipts.extend(flush_lifecycle(&store, &reporter, task_id).await?);
    Ok(receipts)
}
