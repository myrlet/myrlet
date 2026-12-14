//! Ordered Worker lifecycle reporting: the serialized boundary between execution and the
//! Hub Task lifecycle (`worker-protocol.md#lifecycle-reporting`, `task-model.md#lifecycle`).
//!
//! One `task_claims` row owns the ordering fence: reports must arrive with the next
//! contiguous sequence; an exact retry is acknowledged as a duplicate, and a stale, gapped,
//! or conflicting report is refused. Rounds open only on actual execution evidence, settle
//! only through an explicit `Settle`, and Finish is the only proof that releases the claim.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use protocol::{
    ActivityData, ActivityItem, ActivityStatus, HubEventEnvelope, LifecycleEvent, LifecycleReceipt,
    LifecycleReport, MessageRole, RoundEndReason, TaskId, TaskStatus, WorkerId,
};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{release_claim, transition_task, EVENT_TASK_FINISHED, EVENT_TASK_LIFECYCLE};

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
) -> Result<(LifecycleReceipt, Vec<HubEventEnvelope>), StoreError> {
    report
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = report.digest();
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let claim = task.claim.as_ref().ok_or(StoreError::InvalidTransition)?;
    // Exact retry first: a lost ACK must be recoverable even after Finish released the claim.
    if report.seq == claim.lifecycle_seq
        && claim.lifecycle_digest.as_deref() == Some(digest.as_str())
    {
        return Ok((
            LifecycleReceipt {
                task_id: task.id,
                seq: report.seq,
                duplicate: true,
            },
            Vec::new(),
        ));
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
    apply(&tx, &mut task, report, &mut events)?;
    tx.execute(
        "UPDATE task_claims SET lifecycle_seq = ?1, lifecycle_digest = ?2 WHERE task_id = ?3",
        params![
            i64::try_from(report.seq).unwrap_or(i64::MAX),
            digest,
            task_id.as_str()
        ],
    )?;
    // `task.finished` already publishes the completion transition; a cancellation Finish
    // emits no such event and still needs a lifecycle invalidation. Every other transition
    // publishes exactly one `task.lifecycle`.
    if !events.iter().any(|event| event.kind == EVENT_TASK_FINISHED) {
        events.push(invalidation(
            EVENT_TASK_LIFECYCLE,
            serde_json::json!({
                "taskId": task_id.as_str(),
                "seq": report.seq,
                "kind": event_kind(&report.event),
                "status": task.status,
            }),
            now_ms,
        ));
    }
    tx.commit()?;
    Ok((
        LifecycleReceipt {
            task_id: task.id,
            seq: report.seq,
            duplicate: false,
        },
        events,
    ))
}

fn event_kind(event: &LifecycleEvent) -> &'static str {
    match event {
        LifecycleEvent::Starting { .. } => "starting",
        LifecycleEvent::Begin { .. } => "begin",
        LifecycleEvent::Rejected { .. } => "rejected",
        LifecycleEvent::Closing => "closing",
        LifecycleEvent::Settle { .. } => "settle",
        LifecycleEvent::Finish => "finish",
    }
}

fn cancelled(task: &TaskRow) -> bool {
    task.status == Some(TaskStatus::Cancelled)
}

/// Whether `request_id` matches the accepted idle input exactly (both absent, or equal).
fn matches_pending(claim: &crate::task_row::ClaimRow, request_id: Option<&str>) -> bool {
    claim.pending_start_request_id.as_deref() == request_id
}

/// Apply one transition to the stored Task inside the serialized transaction.
///
/// Round start and end use the Worker-observed `observedAtMs`, never the Hub ingest time, so
/// a reconnecting Worker's report keeps the real boundary.
fn apply(
    tx: &Transaction<'_>,
    task: &mut TaskRow,
    report: &LifecycleReport,
    events: &mut Vec<HubEventEnvelope>,
) -> Result<(), StoreError> {
    let observed = report.observed_at_ms;
    match &report.event {
        LifecycleEvent::Starting { request_id } => {
            if !cancelled(task) && task.status != Some(TaskStatus::Idle) {
                return Err(StoreError::InvalidTransition);
            }
            if !cancelled(task) {
                transition_task(tx, task, TaskStatus::Starting, observed)?;
                task.status = Some(TaskStatus::Starting);
            }
            tx.execute(
                "UPDATE task_claims SET pending_start_request_id = ?1 WHERE task_id = ?2",
                params![request_id, task.id.as_str()],
            )?;
            if let Some(claim) = task.claim.as_mut() {
                claim.pending_start_request_id = Some(request_id.clone());
            }
        }
        LifecycleEvent::Begin {
            round_number,
            request_id,
        } => {
            let claim = task.claim.as_ref().ok_or(StoreError::InvalidTransition)?;
            let latest = crate::rounds::latest_number(tx, &task.id)?;
            if *round_number != latest + 1 {
                return Err(StoreError::InvalidTransition);
            }
            // Begin is only legal from `starting` (round 1 after a claim, or a new round after
            // an accepted idle input) or from `closing` for a previously accepted pending
            // start. It is never legal directly from `idle` or `running`.
            match task.status {
                Some(TaskStatus::Starting)
                | Some(TaskStatus::Closing)
                | Some(TaskStatus::Cancelled) => {}
                _ => return Err(StoreError::InvalidTransition),
            }
            if !matches_pending(claim, request_id.as_deref()) {
                return Err(StoreError::InvalidTransition);
            }
            if *round_number > 1 && claim.pending_start_request_id.is_none() {
                // Rounds after the first require a real accepted idle boundary, including
                // while draining an order that was sequenced before cancellation.
                return Err(StoreError::InvalidTransition);
            }
            crate::rounds::insert_open_round(
                tx,
                &task.id,
                *round_number,
                request_id.as_deref(),
                observed,
            )?;
            tx.execute(
                "UPDATE task_claims SET pending_start_request_id = NULL WHERE task_id = ?1",
                params![task.id.as_str()],
            )?;
            if task.status != Some(TaskStatus::Cancelled) {
                // Beginning while Closing keeps `closing`: the drain already latched.
                if task.status == Some(TaskStatus::Starting) {
                    transition_task(tx, task, TaskStatus::Running, observed)?;
                    task.status = Some(TaskStatus::Running);
                }
            }
        }
        LifecycleEvent::Rejected { request_id } => {
            if task.status != Some(TaskStatus::Starting) && !cancelled(task) {
                return Err(StoreError::InvalidTransition);
            }
            let claim = task.claim.as_ref().ok_or(StoreError::InvalidTransition)?;
            // A rejected input must name the same accepted idle input it claims to reject.
            if !cancelled(task) && !matches_pending(claim, request_id.as_deref()) {
                return Err(StoreError::InvalidTransition);
            }
            tx.execute(
                "UPDATE task_claims SET pending_start_request_id = NULL, \
                 last_rejected_request_id = ?1 WHERE task_id = ?2",
                params![request_id, task.id.as_str()],
            )?;
            if !cancelled(task) {
                transition_task(tx, task, TaskStatus::Idle, observed)?;
                task.status = Some(TaskStatus::Idle);
            }
        }
        LifecycleEvent::Closing => {
            if task.status.is_some_and(|status| status.is_terminal()) {
                return Err(StoreError::InvalidTransition);
            }
            if task.status != Some(TaskStatus::Closing) {
                transition_task(tx, task, TaskStatus::Closing, observed)?;
                task.status = Some(TaskStatus::Closing);
            }
        }
        LifecycleEvent::Settle {
            round_number,
            reason,
            output,
            usage,
            progress,
        } => {
            let round = crate::rounds::require_open_round(tx, &task.id, *round_number)?;
            let mut result_seq = None;
            if let Some(output) = output {
                validate_output(output, *round_number)?;
                store_output(tx, &task.id, *round_number, output)?;
                result_seq = Some(output.seq);
            }
            if let Some(progress) = progress {
                store_progress(tx, &task.id, *round_number, progress, observed)?;
            }
            crate::rounds::close_round(
                tx,
                &task.id,
                *round_number,
                *reason,
                observed,
                usage.as_ref(),
                result_seq,
            )?;
            debug_assert_eq!(round.number, *round_number);
            if cancelled(task) || task.status == Some(TaskStatus::Closing) {
                // Cancellation is terminal; a latched Close drain stays `closing` even when a
                // pending prompt's accepted work settles.
                return Ok(());
            }
            if task.status != Some(TaskStatus::Running) {
                // Only an open, actually running Round settles into a business transition.
                return Err(StoreError::InvalidTransition);
            }
            let next = match reason {
                RoundEndReason::Idle => TaskStatus::Idle,
                RoundEndReason::Closed
                | RoundEndReason::Terminated
                | RoundEndReason::Cancelled
                | RoundEndReason::Timeout => TaskStatus::Closing,
            };
            transition_task(tx, task, next, observed)?;
            task.status = Some(next);
        }
        LifecycleEvent::Finish => {
            // Finish is only proof that no Round remains open. An open Round — including on a
            // cancelled Task — must be settled first.
            if crate::rounds::open_round(tx, &task.id)?.is_some() {
                return Err(StoreError::InvalidTransition);
            }
            if task.status.is_some_and(|status| status.is_terminal()) {
                // Cancelled already: release the claim, never rewrite the terminal status.
            } else {
                match task.status {
                    Some(TaskStatus::Starting)
                    | Some(TaskStatus::Idle)
                    | Some(TaskStatus::Closing) => {
                        transition_task(tx, task, TaskStatus::Finished, observed)?;
                        task.status = Some(TaskStatus::Finished);
                    }
                    _ => return Err(StoreError::InvalidTransition),
                }
            }
            release_claim(tx, &task.id, observed)?;
            if task.status == Some(TaskStatus::Finished) {
                events.push(invalidation(
                    EVENT_TASK_FINISHED,
                    serde_json::json!({
                        "taskId": task.id.as_str(),
                        "status": TaskStatus::Finished.as_str(),
                    }),
                    observed,
                ));
                let reloaded = load_task(tx, &task.id)?;
                events.extend(crate::commands::promote_siblings(tx, &reloaded, observed)?);
            }
        }
    }
    Ok(())
}

/// A canonical Round output is a complete assistant message or a real output Activity, and
/// it must name the Round it settles.
fn validate_output(item: &ActivityItem, round_number: u32) -> Result<(), StoreError> {
    if item.round_number != Some(round_number) {
        return Err(StoreError::invalid(
            "the settle output must name the Round it settles explicitly",
        ));
    }
    match &item.data {
        ActivityData::Message(message)
            if message.role == MessageRole::Assistant
                && message.status == ActivityStatus::Completed => {}
        ActivityData::Output(_) => {}
        _ => {
            return Err(StoreError::invalid(
                "the Round output is not a complete final output",
            ))
        }
    }
    Ok(())
}

/// Persist the canonical output Activity of a Round.
///
/// Ordinary late telemetry can never rewrite a row that is already canonical (the frozen
/// trigger refuses the update). Settlement may complete an earlier partial item with the same
/// identity, which is the one permitted rewrite.
fn store_output(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    round_number: u32,
    item: &ActivityItem,
) -> Result<(), StoreError> {
    let seq = i64::try_from(item.seq)
        .map_err(|_| StoreError::invalid("activity sequence is out of range"))?;
    let payload = serde_json::to_string(item)
        .map_err(|error| StoreError::corrupt(format!("output could not be stored: {error}")))?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT payload_json FROM task_activity WHERE task_id = ?1 AND seq = ?2",
            params![task_id.as_str(), seq],
            |row| row.get(0),
        )
        .optional()?;
    match existing {
        Some(stored) if stored == payload => Ok(()),
        Some(_) => {
            tx.execute(
                "UPDATE task_activity SET payload_json = ?1, round_number = ?2 WHERE task_id = ?3 AND seq = ?4",
                params![payload, i64::from(round_number), task_id.as_str(), seq],
            )?;
            Ok(())
        }
        None => {
            tx.execute(
                "INSERT INTO task_activity (task_id, seq, round_number, parent_seq, payload_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    task_id.as_str(),
                    seq,
                    i64::from(round_number),
                    item.parent_seq
                        .map(|parent| i64::try_from(parent).unwrap_or(i64::MAX)),
                    payload
                ],
            )?;
            Ok(())
        }
    }
}

fn store_progress(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    round_number: u32,
    progress: &protocol::ProgressReportRequest,
    observed_at_ms: i64,
) -> Result<(), StoreError> {
    if progress.round_number != round_number {
        return Err(StoreError::invalid("progress names a different Round"));
    }
    progress
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let document = String::from_utf8(
        progress
            .report
            .canonical_bytes()
            .map_err(|error| StoreError::invalid(error.to_string()))?,
    )
    .map_err(|_| StoreError::invalid("progress report is not valid UTF-8"))?;
    if let Some(stamps) = crate::rounds::progress_stamps(tx, task_id, round_number)? {
        let identical = crate::rounds::progress_json(tx, task_id, round_number)?.as_deref()
            == Some(document.as_str());
        crate::progress::check_stamp(progress.observed_at_ms, stamps.observed_at_ms, identical)?;
    }
    crate::rounds::write_progress(
        tx,
        task_id,
        round_number,
        &document,
        progress.observed_at_ms,
        observed_at_ms,
    )
}
