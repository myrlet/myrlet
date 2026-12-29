//! Ordered Worker lifecycle reporting: the serialized boundary between execution and the
//! Hub Task lifecycle (`worker-protocol.md#lifecycle-reporting`, `task-model.md#lifecycle`).
//!
//! One `task_claims` row owns the ordering fence: reports must arrive with the next
//! contiguous sequence; an exact retry is acknowledged as a duplicate, and a stale, gapped,
//! or conflicting report is refused. Rounds open only on actual execution evidence, settle
//! only through an explicit `Settle`, and Finish is the only proof that releases the claim.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use protocol::{
    HubEventEnvelope, LifecycleEvent, LifecycleReceipt, LifecycleReport, RoundEndReason, TaskId,
    TaskStatus, WorkerId,
};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{release_claim, transition_task, EVENT_TASK_FINISHED, EVENT_TASK_LIFECYCLE};

/// Current claim lifecycle position for one Worker's claimed Task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimLifecycleState {
    pub seq: u64,
    pub active: bool,
    pub open_round: Option<u32>,
    pub task_status: TaskStatus,
    pub latest_round_reason: Option<RoundEndReason>,
    pub latest_round_ended_at_ms: Option<i64>,
    pub released_at_ms: Option<i64>,
}

/// Read the claim's next lifecycle sequence and open Round for a pull Worker tool.
pub fn claim_lifecycle_state(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<ClaimLifecycleState, StoreError> {
    crate::access::require_claimant(conn, worker_id, task_id)?;
    let task = load_task(conn, task_id)?;
    let claim = task.claim.as_ref().ok_or(StoreError::InvalidTransition)?;
    let open_round = crate::rounds::open_round(conn, task_id)?.map(|round| round.number);
    let (latest_round_reason, latest_round_ended_at_ms) = latest_round_end(conn, task_id)?;
    Ok(ClaimLifecycleState {
        seq: claim.lifecycle_seq,
        active: claim.is_active(),
        open_round,
        task_status: task.status,
        latest_round_reason,
        latest_round_ended_at_ms,
        released_at_ms: claim.released_at_ms,
    })
}

/// One lifecycle commit: receipt, invalidations, and post-commit notification occurrences.
pub struct LifecycleMutation {
    pub receipt: LifecycleReceipt,
    pub events: Vec<HubEventEnvelope>,
    pub notifications: Vec<protocol::EventOccurrence>,
}

/// Record one ordered lifecycle report for a Task this Worker claimed.
///
/// An exact retry of the last accepted report — including a `Finish` whose ACK was lost — is
/// acknowledged as a duplicate before any active-claim check, so a released claim cannot make
/// a lost acknowledgement loop forever or leak the Slot's fate. A cancelled Task still drains
/// previously sequenced reports (including an earlier `Begin`) so its accepted work settles,
/// but cancellation is never overwritten.
pub fn record_lifecycle(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    report: &LifecycleReport,
    now_ms: i64,
) -> Result<LifecycleMutation, StoreError> {
    let tx = conn.transaction()?;
    crate::access::require_claimant(&tx, worker_id, task_id)?;
    report
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = report.digest();
    let task = load_task(&tx, task_id)?;
    let claim = task.claim.as_ref().ok_or(StoreError::InvalidTransition)?;
    // Exact retry first: a lost ACK must be recoverable even after Finish released the claim.
    if report.seq == claim.lifecycle_seq
        && claim.lifecycle_digest.as_deref() == Some(digest.as_str())
    {
        return Ok(LifecycleMutation {
            receipt: LifecycleReceipt {
                task_id: task.id,
                seq: report.seq,
                duplicate: true,
            },
            events: Vec::new(),
            notifications: Vec::new(),
        });
    }
    if !claim.is_active() {
        return Err(StoreError::InvalidTransition);
    }
    if report.seq <= claim.lifecycle_seq {
        return Err(StoreError::StaleWrite);
    }
    if report.seq != claim.lifecycle_seq + 1 {
        return Err(StoreError::LifecycleGap);
    }
    let mut events = Vec::new();
    let status = apply(&tx, &task, report, &mut events, now_ms)?;
    let entered_failed = status == TaskStatus::Failed && task.status != status;
    let finished = matches!(report.event, LifecycleEvent::Finish) && status == TaskStatus::Finished;
    if finished {
        events.push(invalidation(
            EVENT_TASK_FINISHED,
            serde_json::json!({
                "taskId": task.id.as_str(),
                "status": TaskStatus::Finished.as_str(),
            }),
            now_ms,
        ));
        let reloaded = load_task(&tx, &task.id)?;
        events.extend(crate::commands::promote_siblings(&tx, &reloaded, now_ms)?);
    } else {
        // Finish after failure or cancellation still invalidates lifecycle state.
        events.push(invalidation(
            EVENT_TASK_LIFECYCLE,
            serde_json::json!({
                "taskId": task_id.as_str(),
                "seq": report.seq,
                "kind": event_kind(&report.event),
                "status": status,
                "enteredFailed": entered_failed,
            }),
            now_ms,
        ));
    }
    let mut notifications = Vec::new();
    if entered_failed {
        notifications.push(protocol::EventOccurrence::task_failed(
            task.space_id.clone(),
            task.id.clone(),
            now_ms,
        ));
    } else if finished && task.status != status {
        notifications.push(protocol::EventOccurrence::task_finished(
            task.space_id.clone(),
            task.id.clone(),
            now_ms,
        ));
    }
    tx.execute(
        "UPDATE task_claims SET lifecycle_seq = ?1, lifecycle_digest = ?2 WHERE task_id = ?3",
        params![
            i64::try_from(report.seq).unwrap_or(i64::MAX),
            digest,
            task_id.as_str()
        ],
    )?;
    tx.commit()?;
    Ok(LifecycleMutation {
        receipt: LifecycleReceipt {
            task_id: task.id,
            seq: report.seq,
            duplicate: false,
        },
        events,
        notifications,
    })
}

fn latest_round_end(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<(Option<RoundEndReason>, Option<i64>), StoreError> {
    let latest_round: Option<(Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT reason, ended_at_ms FROM task_rounds WHERE task_id = ?1 \
             ORDER BY number DESC LIMIT 1",
            params![task_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(match latest_round {
        Some((reason, ended)) => (reason.as_deref().and_then(RoundEndReason::parse), ended),
        None => (None, None),
    })
}

/// Finish consults the last recorded reason even on older rows missing a reason.
fn last_recorded_reason(
    tx: &Transaction<'_>,
    task_id: &TaskId,
) -> Result<Option<RoundEndReason>, StoreError> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT reason FROM task_rounds WHERE task_id = ?1 AND reason IS NOT NULL \
             ORDER BY number DESC LIMIT 1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw.as_deref().and_then(RoundEndReason::parse))
}

fn event_kind(event: &LifecycleEvent) -> &'static str {
    match event {
        LifecycleEvent::Begin { .. } => "begin",
        LifecycleEvent::Rejected { .. } => "rejected",
        LifecycleEvent::Closing => "closing",
        LifecycleEvent::Terminated { .. } => "terminated",
        LifecycleEvent::Settle { .. } => "settle",
        LifecycleEvent::Finish => "finish",
    }
}

fn manual(task: &TaskRow) -> Result<bool, StoreError> {
    Ok(task.definition()?.execution.completion_policy == protocol::CompletionPolicy::Manual)
}

fn completion_status(task: &TaskRow) -> Result<TaskStatus, StoreError> {
    Ok(if manual(task)? {
        TaskStatus::Idle
    } else {
        TaskStatus::Closing
    })
}

fn begin_round(
    tx: &Transaction<'_>,
    task: &TaskRow,
    number: u32,
    request_id: Option<&str>,
    observed: i64,
) -> Result<TaskStatus, StoreError> {
    if crate::rounds::open_round(tx, &task.id)?.is_some() {
        return Err(StoreError::InvalidTransition);
    }
    // A queued Begin may drain after Close or Cancel. Only the first Round
    // can be startup work without an accepted input.
    let next = match task.status {
        TaskStatus::Starting if number == 1 && request_id.is_none() => TaskStatus::Running,
        TaskStatus::Idle if request_id.is_some() => {
            // Automatic Tasks can resume only after a session-preserving interrupt.
            if number > 1
                && !manual(task)?
                && latest_round_end(tx, &task.id)?.0 != Some(RoundEndReason::Interrupted)
            {
                return Err(StoreError::InvalidTransition);
            }
            TaskStatus::Running
        }
        TaskStatus::Closing | TaskStatus::Cancelled if number == 1 || request_id.is_some() => {
            task.status
        }
        _ => return Err(StoreError::InvalidTransition),
    };
    // insert_open_round enforces contiguous numbering.
    crate::rounds::insert_open_round(tx, &task.id, number, request_id, observed)?;
    Ok(next)
}

fn settle_round(
    tx: &Transaction<'_>,
    task: &TaskRow,
    number: u32,
    reason: RoundEndReason,
    observed: i64,
    now_ms: i64,
    events: &mut Vec<HubEventEnvelope>,
) -> Result<TaskStatus, StoreError> {
    // A late Idle report drains the Round without satisfying dependencies after cancellation.
    let effective = match (task.status, reason) {
        (TaskStatus::Cancelled, RoundEndReason::Idle) => RoundEndReason::Cancelled,
        (TaskStatus::Closing, RoundEndReason::Idle) => return Err(StoreError::InvalidTransition),
        _ => reason,
    };
    crate::rounds::require_open_round(tx, &task.id, number)?;
    crate::rounds::close_round(tx, &task.id, number, effective, observed, now_ms)?;
    if effective == RoundEndReason::Idle {
        events.extend(crate::commands::promote_siblings(tx, task, now_ms)?);
    }
    match (task.status, effective) {
        (TaskStatus::Cancelled, _) => Ok(TaskStatus::Cancelled),
        (TaskStatus::Running | TaskStatus::Closing, RoundEndReason::Terminated) => {
            Ok(TaskStatus::Failed)
        }
        (TaskStatus::Closing, _) => Ok(TaskStatus::Closing),
        (TaskStatus::Running, RoundEndReason::Idle) => completion_status(task),
        (TaskStatus::Running, RoundEndReason::Interrupted) => Ok(TaskStatus::Idle),
        (
            TaskStatus::Running,
            RoundEndReason::Closed | RoundEndReason::Cancelled | RoundEndReason::Timeout,
        ) => Ok(TaskStatus::Closing),
        _ => Err(StoreError::InvalidTransition),
    }
}

fn finish_status(tx: &Transaction<'_>, task: &TaskRow) -> Result<TaskStatus, StoreError> {
    if crate::rounds::open_round(tx, &task.id)?.is_some() {
        return Err(StoreError::InvalidTransition);
    }
    match task.status {
        status if status.is_terminal() => Ok(status),
        // Older databases may have settled a terminated Round into Closing.
        TaskStatus::Closing
            if last_recorded_reason(tx, &task.id)? == Some(RoundEndReason::Terminated) =>
        {
            Ok(TaskStatus::Failed)
        }
        TaskStatus::Starting | TaskStatus::Idle | TaskStatus::Closing => Ok(TaskStatus::Finished),
        _ => Err(StoreError::InvalidTransition),
    }
}

/// Keep the original row for detecting status changes. Round boundaries use
/// Worker observation time, while the Task and events use Hub receipt time.
fn apply(
    tx: &Transaction<'_>,
    task: &TaskRow,
    report: &LifecycleReport,
    events: &mut Vec<HubEventEnvelope>,
    now_ms: i64,
) -> Result<TaskStatus, StoreError> {
    let observed = report.observed_at_ms;
    let next = match &report.event {
        LifecycleEvent::Begin {
            round_number,
            request_id,
        } => begin_round(tx, task, *round_number, request_id.as_deref(), observed)?,
        LifecycleEvent::Rejected { request_id } => {
            let startup = task.status == TaskStatus::Starting && request_id.is_none();
            let idle_input = task.status == TaskStatus::Idle && request_id.is_some();
            if !startup && !idle_input && task.status != TaskStatus::Cancelled {
                return Err(StoreError::InvalidTransition);
            }
            tx.execute(
                "UPDATE task_claims SET pending_start_request_id = NULL, \
                 last_rejected_request_id = ?1 WHERE task_id = ?2",
                params![request_id, task.id.as_str()],
            )?;
            if startup {
                completion_status(task)?
            } else {
                task.status
            }
        }
        LifecycleEvent::Closing if task.status == TaskStatus::Cancelled => TaskStatus::Cancelled,
        LifecycleEvent::Closing => TaskStatus::Closing,
        LifecycleEvent::Terminated { .. } => {
            if crate::rounds::latest_number(tx, &task.id)? != 0 {
                return Err(StoreError::InvalidTransition);
            }
            match task.status {
                TaskStatus::Cancelled => TaskStatus::Cancelled,
                TaskStatus::Starting | TaskStatus::Idle | TaskStatus::Closing => TaskStatus::Failed,
                _ => return Err(StoreError::InvalidTransition),
            }
        }
        LifecycleEvent::Settle {
            round_number,
            reason,
        } => settle_round(tx, task, *round_number, *reason, observed, now_ms, events)?,
        LifecycleEvent::Finish => finish_status(tx, task)?,
    };
    if next != task.status {
        transition_task(tx, task, next, now_ms)?;
        if let LifecycleEvent::Terminated { diagnostic } = &report.event {
            tx.execute(
                "UPDATE tasks SET failure_diagnostic = ?1 WHERE id = ?2",
                params![diagnostic, task.id.as_str()],
            )?;
        }
    }
    if matches!(report.event, LifecycleEvent::Finish) {
        release_claim(tx, &task.id, now_ms)?;
    }
    Ok(next)
}
