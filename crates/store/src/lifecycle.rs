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
    pub task_status: Option<TaskStatus>,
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
    let latest_round: Option<(Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT reason, ended_at_ms FROM task_rounds WHERE task_id = ?1 \
             ORDER BY number DESC LIMIT 1",
            params![task_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (latest_round_reason, latest_round_ended_at_ms) = match latest_round {
        Some((reason, ended)) => (reason.as_deref().and_then(RoundEndReason::parse), ended),
        None => (None, None),
    };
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

/// Record one ordered lifecycle report for a Task this Worker claimed.
///
/// An exact retry of the last accepted report — including a `Finish` whose ACK was lost — is
/// acknowledged as a duplicate before any active-claim check, so a released claim cannot make
/// a lost acknowledgement loop forever or leak the Slot's fate. A cancelled Task still drains
/// previously sequenced reports (including an earlier `Begin`) so its accepted work settles,
/// but cancellation is never overwritten.
/// One lifecycle commit: receipt, invalidations, and post-commit notification occurrences.
pub struct LifecycleMutation {
    pub receipt: LifecycleReceipt,
    pub events: Vec<HubEventEnvelope>,
    pub notifications: Vec<protocol::EventOccurrence>,
}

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
    let mut task = task;
    let status_before = task.status;
    apply(&tx, &mut task, report, &mut events, now_ms)?;
    let entered_failed =
        task.status == Some(TaskStatus::Failed) && status_before != Some(TaskStatus::Failed);
    let mut notifications = Vec::new();
    if entered_failed {
        notifications.push(protocol::EventOccurrence::task_failed(
            task.space_id.clone(),
            task.id.clone(),
            now_ms,
        ));
    }
    if matches!(&report.event, LifecycleEvent::Finish)
        && task.status == Some(TaskStatus::Finished)
        && status_before != Some(TaskStatus::Finished)
    {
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
    // `task.finished` already publishes the completion transition; a failed or cancelled
    // Finish emits no such event and still needs a lifecycle invalidation. Every other
    // transition publishes exactly one `task.lifecycle`.
    if !events.iter().any(|event| event.kind == EVENT_TASK_FINISHED) {
        events.push(invalidation(
            EVENT_TASK_LIFECYCLE,
            serde_json::json!({
                "taskId": task_id.as_str(),
                "seq": report.seq,
                "kind": event_kind(&report.event),
                "status": task.status,
                "enteredFailed": entered_failed,
            }),
            now_ms,
        ));
    }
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

/// The reason of the Task's latest Round, if it has one.
fn latest_round_reason(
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

fn cancelled(task: &TaskRow) -> bool {
    task.status == Some(TaskStatus::Cancelled)
}

/// Apply one transition to the stored Task inside the serialized transaction.
///
/// Round start and end use the Worker-observed `observedAtMs`, never the Hub ingest time, so
/// a reconnecting Worker's report keeps the real boundary. An accepted Append is not a
/// lifecycle event: the Task stays `idle` until `Begin`.
fn apply(
    tx: &Transaction<'_>,
    task: &mut TaskRow,
    report: &LifecycleReport,
    events: &mut Vec<HubEventEnvelope>,
    now_ms: i64,
) -> Result<(), StoreError> {
    let observed = report.observed_at_ms;
    let manual = || {
        task.definition()
            .map(|def| def.execution.completion_policy == protocol::CompletionPolicy::Manual)
    };
    match &report.event {
        LifecycleEvent::Begin {
            round_number,
            request_id,
        } => {
            if task.claim.is_none() {
                return Err(StoreError::InvalidTransition);
            }
            let latest = crate::rounds::latest_number(tx, &task.id)?;
            if latest.checked_add(1) != Some(*round_number) {
                return Err(StoreError::InvalidTransition);
            }
            if crate::rounds::open_round(tx, &task.id)?.is_some() {
                return Err(StoreError::InvalidTransition);
            }
            let first = *round_number == 1;
            if first {
                match task.status {
                    Some(TaskStatus::Idle) => {
                        // A zero-Round Idle Task starts Round 1 only through accepted idle input.
                        if request_id.is_none() {
                            return Err(StoreError::InvalidTransition);
                        }
                    }
                    Some(TaskStatus::Starting) => {
                        if request_id.is_some() {
                            return Err(StoreError::InvalidTransition);
                        }
                    }
                    Some(TaskStatus::Closing) | Some(TaskStatus::Cancelled) => {
                        // Already-draining Tasks may receive an initial Begin that was queued
                        // before Close or Cancel committed, with or without an idle request ID.
                    }
                    _ => return Err(StoreError::InvalidTransition),
                }
            } else {
                // A normal automatic Task moves to Closing when its Round settles and never
                // starts another Round. Interrupted is the exception: a session-preserving
                // Interrupt leaves an Auto Task live idle, and a later Append may resume it.
                // Manual Tasks and Closing/Cancelled Tasks resume through their own rules.
                let auto_resume_after_interrupt = if manual()? {
                    false
                } else {
                    let previous_reason: Option<String> = tx
                        .query_row(
                            "SELECT reason FROM task_rounds WHERE task_id = ?1 AND number = ?2",
                            params![task.id.as_str(), latest],
                            |row| row.get(0),
                        )
                        .optional()?
                        .flatten();
                    task.status == Some(TaskStatus::Idle)
                        && previous_reason.as_deref().and_then(|raw| match raw {
                            "interrupted" => Some(RoundEndReason::Interrupted),
                            _ => None,
                        }) == Some(RoundEndReason::Interrupted)
                };
                if request_id.is_none()
                    || (!auto_resume_after_interrupt
                        && !manual()?
                        && task.status != Some(TaskStatus::Closing)
                        && !cancelled(task))
                {
                    return Err(StoreError::InvalidTransition);
                }
                match task.status {
                    Some(TaskStatus::Idle)
                    | Some(TaskStatus::Closing)
                    | Some(TaskStatus::Cancelled) => {}
                    _ => return Err(StoreError::InvalidTransition),
                }
            }
            crate::rounds::insert_open_round(
                tx,
                &task.id,
                *round_number,
                request_id.as_deref(),
                observed,
            )?;
            if !cancelled(task)
                && matches!(
                    task.status,
                    Some(TaskStatus::Starting) | Some(TaskStatus::Idle)
                )
            {
                transition_task(tx, task, TaskStatus::Running, now_ms)?;
                task.status = Some(TaskStatus::Running);
            }
        }
        LifecycleEvent::Rejected { request_id } => {
            let startup = task.status == Some(TaskStatus::Starting) && request_id.is_none();
            let idle_input = task.status == Some(TaskStatus::Idle) && request_id.is_some();
            if !startup && !idle_input && !cancelled(task) {
                return Err(StoreError::InvalidTransition);
            }
            tx.execute(
                "UPDATE task_claims SET pending_start_request_id = NULL, \
                 last_rejected_request_id = ?1 WHERE task_id = ?2",
                params![request_id, task.id.as_str()],
            )?;
            if startup && !cancelled(task) {
                let next = if manual()? {
                    TaskStatus::Idle
                } else {
                    TaskStatus::Closing
                };
                transition_task(tx, task, next, now_ms)?;
                task.status = Some(next);
            }
        }
        LifecycleEvent::Closing => {
            if cancelled(task) {
                return Ok(());
            }
            if task.status != Some(TaskStatus::Closing) {
                transition_task(tx, task, TaskStatus::Closing, now_ms)?;
                task.status = Some(TaskStatus::Closing);
            }
        }
        LifecycleEvent::Terminated { diagnostic } => {
            if crate::rounds::latest_number(tx, &task.id)? != 0 {
                return Err(StoreError::InvalidTransition);
            }
            if cancelled(task) {
                return Ok(());
            }
            if task.status != Some(TaskStatus::Starting)
                && task.status != Some(TaskStatus::Idle)
                && task.status != Some(TaskStatus::Closing)
            {
                return Err(StoreError::InvalidTransition);
            }
            transition_task(tx, task, TaskStatus::Failed, now_ms)?;
            tx.execute(
                "UPDATE tasks SET failure_diagnostic = ?1 WHERE id = ?2",
                params![diagnostic, task.id.as_str()],
            )?;
            task.status = Some(TaskStatus::Failed);
            task.failure_diagnostic = Some(diagnostic.clone());
        }
        LifecycleEvent::Settle {
            round_number,
            reason,
        } => {
            // A Task already cancelled cannot gain new idle satisfaction from a late
            // report: cancellation was durable before this settlement. The report still
            // drains the open Round, recorded as `cancelled`, and never promotes
            // dependents. An idle Round settled before cancellation keeps its own row and
            // stays monotonically satisfied.
            let effective = if *reason == RoundEndReason::Idle && cancelled(task) {
                RoundEndReason::Cancelled
            } else {
                *reason
            };
            if effective == RoundEndReason::Idle && task.status == Some(TaskStatus::Closing) {
                return Err(StoreError::InvalidTransition);
            }
            let round = crate::rounds::require_open_round(tx, &task.id, *round_number)?;
            crate::rounds::close_round(tx, &task.id, *round_number, effective, observed, now_ms)?;
            debug_assert_eq!(round.number, *round_number);
            if effective == RoundEndReason::Idle {
                // A durable Round settlement is the only evidence that satisfies an
                // `idle` dependency. Promotion is monotonic: later Rounds or cancellation
                // never remove the settled Round, so dependents stay eligible.
                events.extend(crate::commands::promote_siblings(tx, task, now_ms)?);
            }
            if cancelled(task) {
                return Ok(());
            }
            if effective == RoundEndReason::Terminated {
                // A terminated settlement is the Worker/Hub fact that handling ended
                // abnormally. It moves the Task straight to the terminal `failed` state;
                // cancellation was handled above and is never overwritten.
                if !matches!(
                    task.status,
                    Some(TaskStatus::Running) | Some(TaskStatus::Closing)
                ) {
                    return Err(StoreError::InvalidTransition);
                }
                transition_task(tx, task, TaskStatus::Failed, now_ms)?;
                task.status = Some(TaskStatus::Failed);
                return Ok(());
            }
            if task.status == Some(TaskStatus::Closing) {
                return Ok(());
            }
            if task.status != Some(TaskStatus::Running) {
                return Err(StoreError::InvalidTransition);
            }
            let next = match effective {
                RoundEndReason::Idle => {
                    // Ordinary Round completion is a durable idle settlement under both
                    // policies. Auto enters Closing without exposing an intermediate Idle
                    // status; Manual exposes actionable Idle.
                    if manual()? {
                        TaskStatus::Idle
                    } else {
                        TaskStatus::Closing
                    }
                }
                RoundEndReason::Interrupted => TaskStatus::Idle,
                RoundEndReason::Closed | RoundEndReason::Cancelled | RoundEndReason::Timeout => {
                    TaskStatus::Closing
                }
                RoundEndReason::Terminated => unreachable!("terminated handled above"),
            };
            transition_task(tx, task, next, now_ms)?;
            task.status = Some(next);
        }
        LifecycleEvent::Finish => {
            if crate::rounds::open_round(tx, &task.id)?.is_some() {
                return Err(StoreError::InvalidTransition);
            }
            if !task.status.is_some_and(|status| status.is_terminal()) {
                let next = match task.status {
                    Some(TaskStatus::Starting) | Some(TaskStatus::Idle) => TaskStatus::Finished,
                    Some(TaskStatus::Closing) => {
                        // A database from before `failed` existed may still hold a Task that
                        // already settled its latest Round as `terminated` under `closing`.
                        // Finishing it now must record `failed`, never `finished`.
                        if latest_round_reason(tx, &task.id)? == Some(RoundEndReason::Terminated) {
                            TaskStatus::Failed
                        } else {
                            TaskStatus::Finished
                        }
                    }
                    _ => return Err(StoreError::InvalidTransition),
                };
                transition_task(tx, task, next, now_ms)?;
                task.status = Some(next);
            }
            release_claim(tx, &task.id, now_ms)?;
            if task.status == Some(TaskStatus::Finished) {
                events.push(invalidation(
                    EVENT_TASK_FINISHED,
                    serde_json::json!({
                        "taskId": task.id.as_str(),
                        "status": TaskStatus::Finished.as_str(),
                    }),
                    now_ms,
                ));
                let reloaded = load_task(tx, &task.id)?;
                events.extend(crate::commands::promote_siblings(tx, &reloaded, now_ms)?);
            }
        }
    }
    Ok(())
}
