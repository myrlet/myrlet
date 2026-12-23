//! Combined fleet/Inbox wake orchestration behind `watch --until any`.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use tokio::time::Instant;

use client::Client;
use protocol::{InboxCursor, InboxMessage, TaskId};

use super::fleet::{
    arm_settled_baseline, observe_fleet_settled, settled_candidates, verify_pending_baseline,
};
use super::fleet_scan::{next_watermark_step, TaskScan, TaskStep, WatermarkStep};
use super::inbox_wait::{InboxStep, InboxWatch};
use super::resume::{
    self, ActiveInboxScan, Check, CompletedInboxScan, InboxScanStep, ResumeDriver, ResumeInterest,
};
use super::{finish_wait, Backoff, EventCursor, TARGET_POLL_INTERVAL};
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
    let mut messages: Vec<InboxMessage> = Vec::new();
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
            let end = resume::check_end(deadline);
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
            if state.inbox_scan.is_none() {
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
                state.inbox_scan = Some(ActiveInboxScan::new(
                    event.created_at_ms,
                    after.cloned(),
                    resume.received_position(),
                ));
            }
            let step = state
                .inbox_scan
                .as_mut()
                .expect("inbox scan was just created")
                .next_step(client, deadline)
                .await?;
            match step {
                InboxScanStep::Progress => continue,
                InboxScanStep::Retry => return Ok(None),
                InboxScanStep::TimedOut => {
                    let partial = state
                        .inbox_scan
                        .as_ref()
                        .map(|scan| scan.messages().to_vec())
                        .unwrap_or_default();
                    if partial.is_empty() {
                        return Ok(None);
                    }
                    return Ok(Some(WatchDecision::matched_any(
                        Vec::new(),
                        resume::watch_inbox_messages(partial),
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
        terminals,
        resume::watch_inbox_messages(messages),
        cursor,
    )))
}

fn deadline_any_decision(
    inbox: &mut InboxWatch,
    after: Option<&InboxCursor>,
    resume_state: &CombinedResumeState,
    resume_enabled: bool,
) -> WatchDecision {
    let poll = inbox.take_deadline_poll();
    let mut raw_messages = poll.messages;
    if let Some(scan) = &resume_state.inbox_scan {
        for message in scan.messages() {
            if !raw_messages
                .iter()
                .any(|existing| existing.id == message.id)
            {
                raw_messages.push(message.clone());
            }
        }
    }
    let cursor = if let Some(after) = after {
        Some(after.encode())
    } else if resume_enabled {
        None
    } else {
        inbox.cursor_string()
    };
    if raw_messages.is_empty() {
        return WatchDecision::timeout(Vec::new()).with_inbox_cursor(cursor);
    }
    let messages = raw_messages
        .into_iter()
        .map(WatchInboxMessage::from)
        .collect();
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
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let mut resume = ResumeDriver::spawn(
        client,
        cursor.after_event,
        cursor.epoch,
        ResumeInterest::Any,
    );
    let resume_after = after.clone();
    let result = match wait_any(client, after, deadline, &mut resume, &resume_after, stderr).await {
        Ok(decision) => Ok(decision),
        Err(CliError::Timeout) => Ok(WatchDecision::timeout(Vec::new())),
        Err(error) => Err(error),
    };
    super::emit_resume_diagnostic(&mut resume, stderr);
    let result = result.map(|decision| resume.decorate(decision));
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_any<W: Write>(
    client: &Client,
    after: Option<InboxCursor>,
    deadline: Option<Instant>,
    resume: &mut ResumeDriver,
    resume_after: &Option<InboxCursor>,
    stderr: &mut W,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    let mut watermark_backoff = Backoff::new();
    let mut next_watermark_at = Instant::now();
    let mut task_scan = TaskScan::new();
    let mut inbox = InboxWatch::new(after);
    let mut watermark: Option<i64> = None;
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    let mut pending_baseline: HashMap<String, u32> = HashMap::new();
    let mut settled_armed = false;
    let mut next_task_poll = Instant::now();
    let mut resume_state = CombinedResumeState::default();
    loop {
        super::emit_resume_diagnostic(resume, stderr);
        let poll_started = Instant::now();
        if let Some(decision) = resume_any_step(
            client,
            resume,
            resume_after.as_ref(),
            &mut resume_state,
            deadline,
        )
        .await?
        {
            return Ok(decision);
        }
        let poll_tasks = watermark.is_some() && Instant::now() >= next_task_poll;
        let poll_watermark = watermark.is_none() && Instant::now() >= next_watermark_at;
        // While the fleet watermark is still being acquired, poll the Inbox concurrently so
        // a slow or retrying Stats route cannot starve Inbox progress until the deadline.
        // Once a retryable Stats failure schedules its own bounded retry delay, Inbox pages
        // keep progressing without reissuing Stats on every page.
        let (task_step, inbox_step, watermark_step) = match (watermark, poll_tasks) {
            (None, _) if poll_watermark => {
                let (watermark_step, inbox_step) = tokio::join!(
                    next_watermark_step(client, deadline),
                    inbox.next_step(client, deadline)
                );
                (None, inbox_step, Some(watermark_step))
            }
            (None, _) => (None, inbox.next_step(client, deadline).await, None),
            (Some(_), true) => {
                let (task_step, inbox_step) = tokio::join!(
                    task_scan.next_step(client, deadline),
                    inbox.next_step(client, deadline)
                );
                (Some(task_step), inbox_step, None)
            }
            (Some(_), false) => (None, inbox.next_step(client, deadline).await, None),
        };
        let mut watermark_ready = false;
        let mut watermark_timed_out = false;
        let mut watermark_error = None;
        if let Some(result) = watermark_step {
            match result {
                Ok(WatermarkStep::Ready(value)) => {
                    watermark = Some(value);
                    watermark_ready = true;
                }
                Ok(WatermarkStep::Retry) => {
                    next_watermark_at = Instant::now() + watermark_backoff.take();
                }
                Ok(WatermarkStep::TimedOut) | Err(CliError::Timeout) => {
                    watermark_timed_out = true;
                }
                Err(error) => watermark_error = Some(error),
            }
        }
        let task_timed_out = task_step
            .as_ref()
            .is_some_and(|result| matches!(result, Err(CliError::Timeout)));
        let mut inbox_timed_out = matches!(&inbox_step, Err(CliError::Timeout));
        let mut made_progress = watermark_ready;
        let mut any_ready = false;
        let mut task_complete = false;
        let task_page = match task_step {
            Some(step) => match step {
                Ok(TaskStep::Page(page)) => {
                    next_task_poll = if page.complete {
                        Instant::now() + TARGET_POLL_INTERVAL
                    } else {
                        Instant::now()
                    };
                    if !page.complete {
                        made_progress = true;
                    }
                    task_complete = page.complete;
                    Some(page)
                }
                Ok(TaskStep::Retry) => {
                    next_task_poll = Instant::now() + TARGET_POLL_INTERVAL;
                    None
                }
                Err(CliError::Timeout) => None,
                Err(error) => return Err(error),
            },
            None => None,
        };
        let inbox_poll = match inbox_step {
            Ok(InboxStep::Progress) => {
                made_progress = true;
                None
            }
            Ok(InboxStep::Ready(poll)) => {
                any_ready = true;
                Some(poll)
            }
            Ok(InboxStep::TimedOut) => {
                inbox_timed_out = true;
                Some(inbox.take_deadline_poll())
            }
            Ok(InboxStep::Retry) | Err(CliError::Timeout) => None,
            Err(error) => return Err(error),
        };

        let mut matched_rounds = Vec::new();
        let mut baseline_timed_out = false;
        if let Some(page) = task_page {
            if !settled_armed {
                let watermark = watermark.expect("a task scan follows watermark acquisition");
                match arm_settled_baseline(
                    client,
                    &page.tasks,
                    watermark,
                    &mut settled_baseline,
                    &mut pending_baseline,
                    deadline,
                )
                .await
                {
                    Ok(matched) => matched_rounds.extend(matched),
                    Err(CliError::Timeout) => baseline_timed_out = true,
                    Err(error) => return Err(error),
                }
            } else {
                let watermark = watermark.expect("a task scan follows watermark acquisition");
                match verify_pending_baseline(
                    client,
                    &page.tasks,
                    watermark,
                    &mut pending_baseline,
                    deadline,
                )
                .await
                {
                    Ok(mut matched) => matched_rounds.append(&mut matched),
                    Err(CliError::Timeout) => baseline_timed_out = true,
                    Err(error) => return Err(error),
                }
                if !baseline_timed_out {
                    let candidates = settled_candidates(&page.tasks, &mut settled_baseline);
                    matched_rounds.extend(
                        observe_fleet_settled(client, candidates, &settled_baseline, deadline)
                            .await?,
                    );
                }
            }
            if task_complete {
                settled_armed = true;
                any_ready = true;
            }
        }
        let (mut matched_messages, mut cursor): (Vec<WatchInboxMessage>, Option<String>) =
            match inbox_poll {
                Some(poll) => {
                    let matched_cursor = poll.cursor.map(|cursor| cursor.encode());
                    let messages = poll
                        .messages
                        .into_iter()
                        .map(WatchInboxMessage::from)
                        .collect();
                    let fallback = if resume.enabled() && resume_after.is_none() {
                        None
                    } else {
                        inbox.cursor_string()
                    };
                    (messages, matched_cursor.or(fallback))
                }
                None => (
                    Vec::new(),
                    if resume.enabled() && resume_after.is_none() {
                        None
                    } else {
                        inbox.cursor_string()
                    },
                ),
            };
        if let Some(error) = watermark_error {
            return Err(error);
        }
        if !matched_rounds.is_empty() || !matched_messages.is_empty() {
            if let Some(scan) = &resume_state.inbox_scan {
                let partial = scan.messages();
                if !partial.is_empty() {
                    for message in partial {
                        if !matched_messages
                            .iter()
                            .any(|existing| existing.id == message.id)
                        {
                            matched_messages.push(WatchInboxMessage::from(message.clone()));
                        }
                    }
                    cursor = resume_after.as_ref().map(InboxCursor::encode);
                }
            }
            if resume.enabled() && resume_after.is_none() {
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
                resume_after.as_ref(),
                &resume_state,
                resume.enabled(),
            ));
        }
        if made_progress {
            backoff.reset();
            continue;
        }
        if any_ready {
            backoff.reset();
            let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
            if resume::pause_or_event(resume, deadline, delay)
                .await
                .is_err()
            {
                return Ok(deadline_any_decision(
                    &mut inbox,
                    resume_after.as_ref(),
                    &resume_state,
                    resume.enabled(),
                ));
            }
            continue;
        }
        if resume::pause_or_event(resume, deadline, backoff.take())
            .await
            .is_err()
        {
            return Ok(deadline_any_decision(
                &mut inbox,
                resume_after.as_ref(),
                &resume_state,
                resume.enabled(),
            ));
        }
    }
}
