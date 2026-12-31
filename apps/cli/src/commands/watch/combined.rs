//! Combined fleet/Inbox wake orchestration behind `watch --until any`.

use std::collections::{HashMap, HashSet};
use std::io::Write;

use tokio::time::Instant;

use client::Client;
use protocol::{InboxCursor, TaskId};

use super::fleet::{
    arm_settled_baseline, observe_fleet_settled, settled_candidates, verify_pending_baseline,
};
use super::fleet_scan::{next_watermark_step, TaskPage, TaskScan, TaskStep, WatermarkStep};
use super::inbox_wait::{InboxStep, InboxWatch};
use super::resume::{
    self, ActiveInboxScan, Check, CompletedInboxScan, InboxScanStep, ResumeDriver, ResumeInterest,
};
use super::{Backoff, EventCursor, TARGET_POLL_INTERVAL};
use crate::output::{WatchDecision, WatchInboxMessage, WatchTerminal};
use crate::CliError;

/// Pending page scan and completed coverage for resumed Inbox hints.
#[derive(Default)]
struct CombinedResumeState {
    position: Option<(u64, String)>,
    inbox_scan: Option<ActiveInboxScan>,
    completed_scan: Option<CompletedInboxScan>,
}

impl CombinedResumeState {
    fn for_event(&mut self, event_seq: u64, epoch_id: &str) {
        let position = (event_seq, epoch_id.to_owned());
        if self.position.as_ref() != Some(&position) {
            self.position = Some(position);
            self.inbox_scan = None;
        }
    }

    fn partial_messages(&self) -> &[WatchInboxMessage] {
        self.inbox_scan
            .as_ref()
            .map(ActiveInboxScan::messages)
            .unwrap_or_default()
    }
}

fn push_unique_messages(target: &mut Vec<WatchInboxMessage>, extra: &[WatchInboxMessage]) {
    let mut unseen: HashSet<_> = extra.iter().map(|message| &message.id).collect();
    for message in target.iter() {
        unseen.remove(&message.id);
    }
    target.extend(
        extra
            .iter()
            .filter(|message| unseen.remove(&message.id))
            .cloned(),
    );
}

/// Cursor fallback when no matched-message cursor is available.
fn fallback_cursor(
    inbox: &InboxWatch,
    after: Option<&InboxCursor>,
    resume_enabled: bool,
) -> Option<String> {
    if let Some(after) = after {
        Some(after.encode())
    } else if resume_enabled {
        None
    } else {
        inbox.cursor_string()
    }
}

/// Confirm resumed settlement and Inbox hints through authoritative reads.
///
/// Consecutive confirmed settlements are coalesced and deduplicated by `(Task, Round)`.
/// A burst of retained `inbox.changed` frames already covered by a completed scan is
/// acknowledged without re-walking the same newest-first range. An unresolved or
/// intervening event stops the pass before the decision cursor advances past it.
async fn resume_any_step(
    client: &Client,
    resume: &mut ResumeDriver,
    after: Option<&InboxCursor>,
    state: &mut CombinedResumeState,
    deadline: Option<Instant>,
) -> Result<Option<WatchDecision>, CliError> {
    let mut terminals: Vec<WatchTerminal> = Vec::new();
    let mut messages: Vec<WatchInboxMessage> = Vec::new();
    while let Some(event) = resume.front_event() {
        state.for_event(event.event_seq, &event.epoch_id);
        if resume::is_settlement(&event) {
            if !messages.is_empty() {
                break;
            }
            let Some(id) = event
                .payload
                .get("taskId")
                .and_then(serde_json::Value::as_str)
                .and_then(|raw| TaskId::new(raw).ok())
            else {
                resume.resolve();
                continue;
            };
            let end = super::poll_end(deadline);
            match resume::settled_task(client, &id, event.created_at_ms, end).await? {
                Check::Unresolved => break,
                Check::Resolved(None) => {
                    resume.resolve();
                    continue;
                }
                Check::Resolved(Some(terminal)) => {
                    resume.resolve();
                    resume::push_unique_round(&mut terminals, terminal);
                }
            }
        } else if event.kind == "inbox.changed" {
            if !terminals.is_empty() {
                break;
            }
            let scan = match state.inbox_scan.as_mut() {
                Some(scan) => scan,
                None => {
                    if state
                        .completed_scan
                        .as_ref()
                        .is_some_and(|scan| scan.covers(&event))
                    {
                        resume.resolve();
                        continue;
                    }
                    if !messages.is_empty() {
                        break;
                    }
                    state.inbox_scan.insert(ActiveInboxScan::new(
                        event.created_at_ms,
                        after.cloned(),
                        resume.received_position(),
                        false,
                    ))
                }
            };
            match scan.next_step(client, deadline).await? {
                InboxScanStep::Progress => continue,
                InboxScanStep::Paused => return Ok(None),
                InboxScanStep::Retry => return Ok(None),
                InboxScanStep::TimedOut => {
                    let partial = scan.messages().to_vec();
                    if partial.is_empty() {
                        return Ok(None);
                    }
                    return Ok(Some(WatchDecision::matched_any(
                        Vec::new(),
                        partial,
                        after.map(InboxCursor::encode),
                    )));
                }
                InboxScanStep::Batch(batch) => {
                    resume.inbox_tail = state.inbox_scan.take();
                    return Ok(Some(WatchDecision::matched_any(
                        Vec::new(),
                        batch,
                        after.map(InboxCursor::encode),
                    )));
                }
                InboxScanStep::Complete(scanned) => {
                    state.completed_scan = state.inbox_scan.as_ref().map(ActiveInboxScan::coverage);
                    state.inbox_scan = None;
                    resume.resolve();
                    if scanned.is_empty() {
                        continue;
                    }
                    messages = scanned;
                }
            }
        } else {
            resume.resolve();
            continue;
        }
    }

    if terminals.is_empty() && messages.is_empty() {
        return Ok(None);
    }
    let cursor = if messages.is_empty() {
        after.map(InboxCursor::encode)
    } else {
        resume::newest_inbox_cursor(&messages)
    };
    Ok(Some(WatchDecision::matched_any(
        terminals, messages, cursor,
    )))
}

fn deadline_any_decision(
    inbox: &mut InboxWatch,
    after: Option<&InboxCursor>,
    resume_state: &CombinedResumeState,
    resume_enabled: bool,
) -> WatchDecision {
    let mut messages = resume::watch_inbox_messages(inbox.take_deadline_poll().messages);
    push_unique_messages(&mut messages, resume_state.partial_messages());
    let cursor = fallback_cursor(inbox, after, resume_enabled);
    if messages.is_empty() {
        return WatchDecision::timeout(Vec::new()).with_inbox_cursor(cursor);
    }
    WatchDecision::matched_any(Vec::new(), messages, cursor)
}

/// Combined wait: wake on a new fleet Round settlement or a new Inbox message.
pub(super) async fn watch_any<W: Write, E: Write>(
    client: &Client,
    after: Option<InboxCursor>,
    cursor: EventCursor,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let deadline = super::deadline(timeout_seconds);
    let mut resume = ResumeDriver::spawn(
        client,
        cursor.after_event,
        cursor.epoch,
        ResumeInterest::Any,
    );
    let result = match wait_any(client, after, deadline, &mut resume, stderr).await {
        Err(CliError::Timeout) => Ok(WatchDecision::timeout(Vec::new())),
        result => result,
    };
    super::emit_resume_diagnostic(&mut resume, stderr);
    resume
        .finish_cli(client, deadline, result?, json, stdout)
        .await
}

async fn fleet_rounds(
    client: &Client,
    page: &TaskPage,
    watermark: i64,
    settled_armed: bool,
    settled_baseline: &mut HashMap<TaskId, u32>,
    pending_baseline: &mut HashMap<TaskId, u32>,
    deadline: Option<Instant>,
) -> Result<(Vec<WatchTerminal>, bool), CliError> {
    if !settled_armed {
        return match arm_settled_baseline(
            client,
            &page.tasks,
            watermark,
            settled_baseline,
            pending_baseline,
            deadline,
        )
        .await
        {
            Ok(matched) => Ok((matched, false)),
            Err(CliError::Timeout) => Ok((Vec::new(), true)),
            Err(error) => Err(error),
        };
    }
    let mut matched =
        match verify_pending_baseline(client, &page.tasks, watermark, pending_baseline, deadline)
            .await
        {
            Ok(matched) => matched,
            Err(CliError::Timeout) => return Ok((Vec::new(), true)),
            Err(error) => return Err(error),
        };
    let candidates = settled_candidates(&page.tasks, settled_baseline);
    matched.extend(observe_fleet_settled(client, candidates, deadline).await?);
    Ok((matched, false))
}

async fn wait_any<W: Write>(
    client: &Client,
    after: Option<InboxCursor>,
    deadline: Option<Instant>,
    resume: &mut ResumeDriver,
    stderr: &mut W,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    let mut watermark_backoff = Backoff::new();
    let mut next_watermark_at = Instant::now();
    let mut task_scan = TaskScan::new();
    let mut inbox = InboxWatch::new(after.clone());
    let mut watermark: Option<i64> = None;
    let mut settled_baseline: HashMap<TaskId, u32> = HashMap::new();
    let mut pending_baseline: HashMap<TaskId, u32> = HashMap::new();
    let mut settled_armed = false;
    let mut next_task_poll = Instant::now();
    let mut resume_state = CombinedResumeState::default();
    loop {
        super::emit_resume_diagnostic(resume, stderr);
        let poll_started = Instant::now();
        if let Some(decision) =
            resume_any_step(client, resume, after.as_ref(), &mut resume_state, deadline).await?
        {
            return Ok(decision);
        }
        let poll_tasks = watermark.is_some() && Instant::now() >= next_task_poll;
        let poll_watermark = watermark.is_none() && Instant::now() >= next_watermark_at;
        // While the fleet watermark is still being acquired, poll the Inbox concurrently so
        // a slow or retrying Stats route cannot starve Inbox progress until the deadline.
        // Once a retryable Stats failure schedules its own bounded retry delay, Inbox pages
        // keep progressing without reissuing Stats on every page.
        let (task_step, inbox_step, watermark_step) = if poll_watermark {
            let (watermark_step, inbox_step) = tokio::join!(
                next_watermark_step(client, deadline),
                inbox.next_step(client, deadline)
            );
            (None, inbox_step, Some(watermark_step))
        } else if poll_tasks {
            let (task_step, inbox_step) = tokio::join!(
                task_scan.next_step(client, deadline),
                inbox.next_step(client, deadline)
            );
            (Some(task_step), inbox_step, None)
        } else {
            (None, inbox.next_step(client, deadline).await, None)
        };
        let (mut made_progress, watermark_timed_out, watermark_error) = match watermark_step {
            None => (false, false, None),
            Some(Ok(WatermarkStep::Ready(value))) => {
                watermark = Some(value);
                (true, false, None)
            }
            Some(Ok(WatermarkStep::Retry)) => {
                next_watermark_at = Instant::now() + watermark_backoff.next_delay();
                (false, false, None)
            }
            Some(Ok(WatermarkStep::TimedOut) | Err(CliError::Timeout)) => (false, true, None),
            Some(Err(error)) => (false, false, Some(error)),
        };
        let (task_page, task_timed_out) = match task_step {
            None => (None, false),
            Some(Ok(TaskStep::Page(page))) => {
                next_task_poll = Instant::now()
                    + if page.complete {
                        TARGET_POLL_INTERVAL
                    } else {
                        std::time::Duration::ZERO
                    };
                made_progress |= !page.complete;
                (Some(page), false)
            }
            Some(Ok(TaskStep::Retry)) => {
                next_task_poll = Instant::now() + TARGET_POLL_INTERVAL;
                (None, false)
            }
            Some(Err(CliError::Timeout)) => (None, true),
            Some(Err(error)) => return Err(error),
        };
        let mut any_ready = false;
        let (inbox_poll, inbox_timed_out) = match inbox_step {
            Ok(InboxStep::Progress) => {
                made_progress = true;
                (None, false)
            }
            Ok(InboxStep::Ready(poll)) => {
                any_ready = true;
                (Some(poll), false)
            }
            Ok(InboxStep::TimedOut) => (Some(inbox.take_deadline_poll()), true),
            Ok(InboxStep::Retry) => (None, false),
            Err(CliError::Timeout) => (None, true),
            Err(error) => return Err(error),
        };

        let (matched_rounds, baseline_timed_out) = if let Some(page) = task_page {
            let Some(wait_watermark) = watermark else {
                return Err(CliError::Runtime(
                    "internal error: task scan observed before watermark acquisition".into(),
                ));
            };
            let (matched, timed_out) = fleet_rounds(
                client,
                &page,
                wait_watermark,
                settled_armed,
                &mut settled_baseline,
                &mut pending_baseline,
                deadline,
            )
            .await?;
            if page.complete {
                settled_armed = true;
                any_ready = true;
            }
            (matched, timed_out)
        } else {
            (Vec::new(), false)
        };
        let (mut matched_messages, mut cursor): (Vec<WatchInboxMessage>, Option<String>) =
            match inbox_poll {
                Some(poll) => {
                    let cursor = poll
                        .cursor
                        .map(|cursor| cursor.encode())
                        .or_else(|| fallback_cursor(&inbox, after.as_ref(), resume.enabled()));
                    (resume::watch_inbox_messages(poll.messages), cursor)
                }
                None => (
                    Vec::new(),
                    fallback_cursor(&inbox, after.as_ref(), resume.enabled()),
                ),
            };
        if let Some(error) = watermark_error {
            return Err(error);
        }
        if !matched_rounds.is_empty() || !matched_messages.is_empty() {
            let partial = resume_state.partial_messages();
            if !partial.is_empty() {
                push_unique_messages(&mut matched_messages, partial);
                cursor = after.as_ref().map(InboxCursor::encode);
            }
            if resume.enabled() && after.is_none() {
                cursor = None;
            }
            return Ok(WatchDecision::matched_any(
                matched_rounds,
                matched_messages,
                cursor,
            ));
        }
        if watermark_timed_out || baseline_timed_out || task_timed_out || inbox_timed_out {
            return Ok(deadline_any_decision(
                &mut inbox,
                after.as_ref(),
                &resume_state,
                resume.enabled(),
            ));
        }
        if made_progress {
            backoff.reset();
            continue;
        }
        let delay = if any_ready {
            backoff.reset();
            TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed())
        } else {
            backoff.next_delay()
        };
        if resume::pause_or_event(resume, deadline, delay)
            .await
            .is_err()
        {
            return Ok(deadline_any_decision(
                &mut inbox,
                after.as_ref(),
                &resume_state,
                resume.enabled(),
            ));
        }
    }
}
