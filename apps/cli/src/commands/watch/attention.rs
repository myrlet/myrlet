//! High-signal Owner attention wait behind `watch --until attention`.
//!
//! The wait polls four authoritative sources and wakes only on Owner-relevant signals:
//! Space Chat messages that explicitly mention `@owner` / `@admin`, new unread or
//! pending-decision Inbox messages, Tasks entering the `failed` terminal state, and
//! approved Workers going offline or new pending Workers waiting for approval. Routine
//! Task states/transitions and peer Space Chat handoffs are ignored.

use std::collections::HashSet;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{
    is_inbox_attention, InboxMessage, SnapshotTaskSummary, SpaceId, TaskId, TaskReadResponse,
    TaskState, TaskStatus, WorkerId,
};

use super::attention_chat::{ChatPoll, ChatWatch};
use super::attention_workers::{WorkerStep, WorkerWatch};
use super::fleet_scan::{next_watermark_step, TaskScan, TaskStep, WatermarkStep};
use super::inbox_wait::{InboxStep, InboxWatch};
use super::resume::{
    self, ActiveInboxScan, Check, CompletedInboxScan, InboxScanStep, ResumeDriver, ResumeInterest,
};
use super::{
    finish_wait, is_not_found, runtime, Backoff, TARGET_POLL_INTERVAL, TARGET_READ_CONCURRENCY,
};
use crate::output::{
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerEvent,
};
use crate::CliError;

/// Deadline decision that preserves confirmed signals from partially scanned sources.
///
/// The Inbox cursor stays at the wait's original baseline so unscanned later pages are
/// never skipped; duplicates on the next wait are acceptable, gaps are not.
fn deadline_attention_decision(inbox: &mut InboxWatch, chats: &mut ChatWatch) -> WatchDecision {
    let poll = inbox.take_deadline_poll();
    let cursor = inbox.cursor_string();
    let messages: Vec<WatchInboxMessage> = poll
        .messages
        .into_iter()
        .filter(is_inbox_attention)
        .map(WatchInboxMessage::from)
        .collect();
    let chat_mentions: Vec<WatchChatMention> = chats
        .take_confirmed_mentions()
        .into_iter()
        .map(WatchChatMention::from)
        .collect();
    if messages.is_empty() && chat_mentions.is_empty() {
        return WatchDecision::timeout(Vec::new()).with_inbox_cursor(cursor);
    }
    WatchDecision::matched_attention(Vec::new(), messages, cursor, chat_mentions, Vec::new())
}

/// Attention decision shared by the CLI wait and the MCP tool.
pub(crate) async fn decision(
    client: &Client,
    space: Option<SpaceId>,
    timeout_seconds: Option<u64>,
) -> Result<WatchDecision, CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let mut sink = std::io::sink();
    run_attention(client, space, None, deadline, &mut sink).await
}

async fn run_attention(
    client: &Client,
    space: Option<SpaceId>,
    after_event: Option<u64>,
    deadline: Option<Instant>,
    stderr: &mut dyn Write,
) -> Result<WatchDecision, CliError> {
    let mut resume = ResumeDriver::spawn(client, after_event, ResumeInterest::Attention);
    let result = match wait_attention(client, space, deadline, &mut resume, stderr).await {
        Ok(decision) => Ok(decision),
        Err(CliError::Timeout) => Ok(WatchDecision::timeout(Vec::new())),
        Err(error) => Err(error),
    };
    super::emit_resume_diagnostic(&mut resume, stderr);
    result.map(|decision| resume.decorate(decision))
}

/// Attention wait: block until any high-signal Owner event is observed.
pub(super) async fn watch_attention<W: Write, E: Write>(
    client: &Client,
    space: Option<SpaceId>,
    after_event: Option<u64>,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let result = run_attention(client, space, after_event, deadline, stderr).await;
    finish_wait(result, Vec::new(), json, stdout).await
}

/// Resume-scan state accumulated while walking replayed `inbox.changed` signals.
#[derive(Default)]
struct AttentionResumeState {
    position: Option<(u64, String)>,
    inbox_scan: Option<ActiveInboxScan>,
    completed_scan: Option<CompletedInboxScan>,
    chat_armed: bool,
    confirmed: Vec<InboxMessage>,
    pending_terminals: Vec<WatchTerminal>,
    pending_workers: Vec<WatchWorkerEvent>,
    /// Whether the bounded Chat budget for the latest arm is exhausted (a failed poll, a
    /// completed scan, or elapsed budget). Successful fast page progress keeps it false so
    /// later pages are followed before finalizing a held decision.
    chat_poll_ready: bool,
    chat_budget_until: Option<Instant>,
}

impl AttentionResumeState {
    fn for_event(&mut self, event_seq: u64, epoch_id: &str) {
        let position = (event_seq, epoch_id.to_owned());
        if self.position.as_ref() != Some(&position) {
            self.position = Some(position);
            self.inbox_scan = None;
            self.chat_armed = false;
        }
    }

    fn add_confirmed(&mut self, messages: Vec<InboxMessage>) {
        for message in messages {
            if !self
                .confirmed
                .iter()
                .any(|existing| existing.id == message.id)
            {
                self.confirmed.push(message);
            }
        }
    }

    fn has_pending_match(&self) -> bool {
        !self.pending_terminals.is_empty() || !self.pending_workers.is_empty()
    }

    fn arm_chat(&mut self) {
        self.chat_armed = true;
        self.chat_poll_ready = false;
        self.chat_budget_until = Some(Instant::now() + TARGET_POLL_INTERVAL);
    }

    fn observe_chat_poll(
        &mut self,
        chats: &ChatWatch,
        progressed: bool,
        exhausted: bool,
        now: Instant,
    ) {
        if !chats.has_pending_resume() {
            self.chat_poll_ready = true;
            return;
        }
        if exhausted {
            self.chat_poll_ready = true;
            return;
        }
        if progressed {
            if self
                .chat_budget_until
                .is_some_and(|deadline| now >= deadline)
            {
                self.chat_poll_ready = true;
            }
            return;
        }
        // A Ready result that still reports pending work means a match returned early.
        self.chat_poll_ready = true;
    }

    fn waiting_for_chat_poll(&self, chats: &ChatWatch) -> bool {
        (self.has_pending_match() || !self.confirmed.is_empty())
            && chats.has_pending_resume()
            && !self.chat_poll_ready
    }

    fn partial_messages(&self) -> Vec<InboxMessage> {
        self.inbox_scan
            .as_ref()
            .map(|scan| {
                scan.messages()
                    .iter()
                    .filter(|message| is_inbox_attention(message))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn resume_attention_decision(
    state: &AttentionResumeState,
    terminals: Vec<WatchTerminal>,
    chat_mentions: Vec<WatchChatMention>,
    workers: Vec<WatchWorkerEvent>,
    partial: Option<Vec<InboxMessage>>,
) -> WatchDecision {
    let mut messages = state.confirmed.clone();
    let partial_present = partial.is_some();
    if let Some(partial) = partial {
        for message in partial {
            if !messages.iter().any(|existing| existing.id == message.id) {
                messages.push(message);
            }
        }
    }
    let cursor = if partial_present {
        None
    } else {
        resume::newest_inbox_cursor(&messages)
    };
    WatchDecision::matched_attention(
        terminals,
        resume::watch_inbox_messages(messages),
        cursor,
        chat_mentions,
        workers,
    )
}

/// Finalize pending resume signals only after a bounded Chat poll has run for the latest
/// arm. While the scan is still incomplete the held cursor stays before the unfinished
/// work; once complete the hold is released and confirmed mentions remain included by the
/// main polling path.
fn finalize_pending_attention(
    state: &mut AttentionResumeState,
    resume: &mut ResumeDriver,
    chats: &mut ChatWatch,
) -> Option<WatchDecision> {
    if !state.has_pending_match() && state.confirmed.is_empty() {
        return None;
    }
    if chats.has_pending_resume() && !state.chat_poll_ready {
        return None;
    }
    if !chats.has_pending_resume() {
        resume.release_cursor();
    }
    let chat_mentions = chats
        .take_confirmed_mentions()
        .into_iter()
        .map(WatchChatMention::from)
        .collect();
    let terminals = std::mem::take(&mut state.pending_terminals);
    let workers = std::mem::take(&mut state.pending_workers);
    Some(resume_attention_decision(
        state,
        terminals,
        chat_mentions,
        workers,
        None,
    ))
}

async fn wait_attention(
    client: &Client,
    space: Option<SpaceId>,
    deadline: Option<Instant>,
    resume: &mut ResumeDriver,
    stderr: &mut dyn Write,
) -> Result<WatchDecision, CliError> {
    let mut inbox = InboxWatch::new(None);
    let mut chats = ChatWatch::new(space);
    let mut workers = WorkerWatch::new();
    let mut failed_watch = FailedWatch::default();
    let mut task_scan = TaskScan::new();
    let mut watermark: Option<i64> = None;
    let mut watermark_backoff = Backoff::new();
    let mut next_watermark_at = Instant::now();
    let mut backoff = Backoff::new();
    let mut resume_state = AttentionResumeState::default();
    loop {
        super::emit_resume_diagnostic(resume, stderr);
        let poll_started = Instant::now();
        if let Some(decision) =
            resume_attention_step(client, resume, &mut chats, &mut resume_state, deadline).await?
        {
            return Ok(decision);
        }
        let poll_watermark = watermark.is_none() && Instant::now() >= next_watermark_at;
        let poll_tasks = watermark.is_some();
        let (inbox_step, chat_step, worker_step, task_step, watermark_step) = tokio::join!(
            inbox.next_step(client, deadline),
            chats.poll(client, deadline),
            workers.poll(client, deadline),
            async {
                if poll_tasks {
                    Some(task_scan.next_step(client, deadline).await)
                } else {
                    None
                }
            },
            async {
                if poll_watermark {
                    Some(next_watermark_step(client, deadline).await)
                } else {
                    None
                }
            },
        );
        let chat_progressed = matches!(&chat_step, Ok(ChatPoll::Progress));
        let chat_exhausted = matches!(
            &chat_step,
            Ok(ChatPoll::Retry | ChatPoll::TimedOut) | Err(_)
        ) || matches!(&chat_step, Ok(ChatPoll::Ready(_)));
        resume_state.observe_chat_poll(&chats, chat_progressed, chat_exhausted, Instant::now());
        let mut made_progress = false;
        let mut any_ready = false;
        let mut timed_out = false;

        if let Some(result) = watermark_step {
            match result {
                Ok(WatermarkStep::Ready(value)) => {
                    watermark = Some(value);
                    watermark_backoff.reset();
                }
                Ok(WatermarkStep::Retry) => {
                    next_watermark_at = Instant::now() + watermark_backoff.take();
                }
                Ok(WatermarkStep::TimedOut) | Err(CliError::Timeout) => timed_out = true,
                Err(error) => return Err(error),
            }
        }

        let mut inbox_messages: Vec<WatchInboxMessage> = Vec::new();
        let mut inbox_cursor = None;
        match inbox_step {
            Ok(InboxStep::Progress) => made_progress = true,
            Ok(InboxStep::Ready(poll)) => {
                any_ready = true;
                if let Some(cursor) = &poll.cursor {
                    inbox.advance_cursor(cursor.clone());
                }
                let matched: Vec<InboxMessage> = poll
                    .messages
                    .into_iter()
                    .filter(is_inbox_attention)
                    .collect();
                if !matched.is_empty() {
                    inbox_cursor = poll.cursor.map(|cursor| cursor.encode());
                    inbox_messages = matched.into_iter().map(WatchInboxMessage::from).collect();
                }
            }
            Ok(InboxStep::TimedOut) | Err(CliError::Timeout) => timed_out = true,
            Ok(InboxStep::Retry) => {}
            Err(error) => return Err(error),
        }

        let mut chat_mentions = Vec::new();
        match chat_step {
            Ok(ChatPoll::Progress) => made_progress = true,
            Ok(ChatPoll::Ready(messages)) => {
                any_ready = true;
                chat_mentions = messages.into_iter().map(WatchChatMention::from).collect();
            }
            Ok(ChatPoll::Retry) => {}
            Ok(ChatPoll::TimedOut) => timed_out = true,
            Err(error) => return Err(error),
        }

        if resume.is_holding() && !chats.has_pending_resume() {
            resume.release_cursor();
        }

        let mut worker_events: Vec<WatchWorkerEvent> = Vec::new();
        match worker_step {
            Ok(WorkerStep::Ready(events)) => {
                any_ready = true;
                worker_events = events;
            }
            Ok(WorkerStep::Retry) => {}
            Ok(WorkerStep::TimedOut) => timed_out = true,
            Err(error) => return Err(error),
        }

        let mut failed_tasks: Vec<WatchTerminal> = Vec::new();
        if let Some(task_step) = task_step {
            match task_step {
                Ok(TaskStep::Page(page)) => {
                    let watermark = watermark.expect("task scan follows watermark acquisition");
                    failed_tasks = failed_watch
                        .observe(client, &page.tasks, watermark, deadline)
                        .await?;
                    if page.complete {
                        any_ready = true;
                    } else {
                        made_progress = true;
                    }
                }
                Ok(TaskStep::Retry) => {
                    let watermark = watermark.expect("task scan follows watermark acquisition");
                    failed_tasks = failed_watch
                        .observe(client, &[], watermark, deadline)
                        .await?;
                }
                Err(CliError::Timeout) => timed_out = true,
                Err(error) => return Err(error),
            }
        }

        let mut has_match = !failed_tasks.is_empty()
            || !inbox_messages.is_empty()
            || !chat_mentions.is_empty()
            || !worker_events.is_empty();
        if !has_match {
            if let Some(decision) =
                resume_attention_step(client, resume, &mut chats, &mut resume_state, deadline)
                    .await?
            {
                return Ok(decision);
            }
            has_match = !inbox_messages.is_empty()
                || !chat_mentions.is_empty()
                || !worker_events.is_empty();
        }
        if has_match {
            // A source that matched while another source was mid-pagination must not drop
            // that other source's already-confirmed attention observations.
            let partial_inbox = inbox.take_deadline_poll();
            for message in partial_inbox
                .messages
                .into_iter()
                .filter(is_inbox_attention)
            {
                if !inbox_messages
                    .iter()
                    .any(|existing| existing.id == message.id)
                {
                    inbox_messages.push(WatchInboxMessage::from(message));
                }
            }
            chat_mentions.extend(
                chats
                    .take_confirmed_mentions()
                    .into_iter()
                    .map(WatchChatMention::from),
            );
            for terminal in std::mem::take(&mut resume_state.pending_terminals) {
                if !failed_tasks
                    .iter()
                    .any(|existing| existing.id == terminal.id)
                {
                    failed_tasks.push(terminal);
                }
            }
            for event in std::mem::take(&mut resume_state.pending_workers) {
                if !worker_events.iter().any(|existing| {
                    existing.worker_id == event.worker_id && existing.event == event.event
                }) {
                    worker_events.push(event);
                }
            }
            if !resume_state.confirmed.is_empty() {
                if let Some(newest) = resume::newest_inbox_cursor(&resume_state.confirmed) {
                    inbox_cursor = Some(newest);
                }
                for message in resume_state.confirmed.clone() {
                    if !inbox_messages
                        .iter()
                        .any(|existing| existing.id == message.id)
                    {
                        inbox_messages.push(WatchInboxMessage::from(message));
                    }
                }
            }
            let cursor = inbox_cursor.or_else(|| inbox.cursor_string());
            return Ok(WatchDecision::matched_attention(
                failed_tasks,
                inbox_messages,
                cursor,
                chat_mentions,
                worker_events,
            ));
        }
        if timed_out {
            return Ok(deadline_attention_with_pending(
                &mut inbox,
                &mut chats,
                &resume_state,
                resume.enabled(),
            ));
        }
        if resume_state.waiting_for_chat_poll(&chats) {
            continue;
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
                return Ok(deadline_attention_with_pending(
                    &mut inbox,
                    &mut chats,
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
            return Ok(deadline_attention_with_pending(
                &mut inbox,
                &mut chats,
                &resume_state,
                resume.enabled(),
            ));
        }
    }
}

/// Preserve any confirmed resume-scan attention messages on a deadline without advancing
/// past the unfinished resume event's safe cursor.
fn deadline_attention_with_pending(
    inbox: &mut InboxWatch,
    chats: &mut ChatWatch,
    resume_state: &AttentionResumeState,
    resume_enabled: bool,
) -> WatchDecision {
    let decision = deadline_attention_decision(inbox, chats);
    let terminals = resume_state.pending_terminals.clone();
    let workers = resume_state.pending_workers.clone();
    let has_pending_match = !terminals.is_empty() || !workers.is_empty();
    let partial = resume_state.partial_messages();
    let mut pending = resume_state.confirmed.clone();
    for message in partial {
        if !pending.iter().any(|existing| existing.id == message.id) {
            pending.push(message);
        }
    }
    if pending.is_empty() && !resume_enabled && !has_pending_match {
        return decision;
    }
    let mut messages = decision.messages;
    for message in pending {
        if !messages.iter().any(|existing| existing.id == message.id) {
            messages.push(WatchInboxMessage::from(message));
        }
    }
    let partial_present = resume_state.inbox_scan.is_some();
    let cursor = if partial_present || (resume_enabled && messages.is_empty()) {
        None
    } else if !resume_state.confirmed.is_empty() {
        resume::newest_inbox_cursor(&resume_state.confirmed)
    } else {
        decision.inbox_cursor
    };
    if messages.is_empty() && decision.chat_mentions.is_empty() && !has_pending_match {
        return WatchDecision::timeout(Vec::new()).with_inbox_cursor(cursor);
    }
    WatchDecision::matched_attention(terminals, messages, cursor, decision.chat_mentions, workers)
}

/// Apply the front resumed-stream event as an attention candidate, confirming it through
/// authoritative reads before acknowledging the decision cursor. Confirmed Inbox signals are
/// returned after one bounded poll even while a slow Space scan is still incomplete, with the
/// cursor held before the unfinished work.
async fn resume_attention_step(
    client: &Client,
    resume: &mut ResumeDriver,
    chats: &mut ChatWatch,
    state: &mut AttentionResumeState,
    deadline: Option<Instant>,
) -> Result<Option<WatchDecision>, CliError> {
    loop {
        // A confirmed match stops replay at that event until one bounded Chat poll has run
        // after the latest arm; later independent events stay queued for the next wait.
        if state.has_pending_match() {
            return Ok(finalize_pending_attention(state, resume, chats));
        }
        let Some(event) = resume.front_event() else {
            return Ok(finalize_pending_attention(state, resume, chats));
        };
        state.for_event(event.event_seq, &event.epoch_id);
        match event.kind.as_str() {
            "task.lifecycle" | "task.finished" if resume::is_failed_entry(&event) => {
                let Some(task_id) = event
                    .payload
                    .get("taskId")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|raw| TaskId::new(raw).ok())
                else {
                    resume.resolve();
                    continue;
                };
                let end = resume::check_end(deadline);
                match resume::failed_task(client, &task_id, end).await? {
                    Check::Unresolved => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    Check::Resolved(None) => {
                        resume.resolve();
                        continue;
                    }
                    Check::Resolved(Some(terminal)) => {
                        resume.resolve();
                        state.pending_terminals.push(terminal);
                        continue;
                    }
                }
            }
            "task.lifecycle" | "task.finished" => {
                resume.resolve();
                continue;
            }
            "inbox.changed" => {
                if state.inbox_scan.is_none() {
                    if state
                        .completed_scan
                        .as_ref()
                        .is_some_and(|scan| scan.covers(&event))
                    {
                        resume.resolve();
                        continue;
                    }
                    if !state.confirmed.is_empty() {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    if !state.chat_armed {
                        chats.resume_from_ms(event.created_at_ms);
                        state.arm_chat();
                    }
                    state.inbox_scan = Some(ActiveInboxScan::new(
                        event.created_at_ms,
                        None,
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
                    InboxScanStep::Retry => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    InboxScanStep::TimedOut => {
                        let partial = state.partial_messages();
                        if partial.is_empty() && state.confirmed.is_empty() {
                            return Ok(None);
                        }
                        let chat_mentions = chats
                            .take_confirmed_mentions()
                            .into_iter()
                            .map(WatchChatMention::from)
                            .collect();
                        return Ok(Some(resume_attention_decision(
                            state,
                            Vec::new(),
                            chat_mentions,
                            Vec::new(),
                            Some(partial),
                        )));
                    }
                    InboxScanStep::Complete(messages) => {
                        state.completed_scan =
                            state.inbox_scan.as_ref().map(ActiveInboxScan::coverage);
                        let matched: Vec<InboxMessage> =
                            messages.into_iter().filter(is_inbox_attention).collect();
                        state.add_confirmed(matched);
                        if chats.has_pending_resume() {
                            resume.hold_cursor();
                        }
                        resume.resolve();
                        state.inbox_scan = None;
                        state.chat_armed = false;
                        continue;
                    }
                }
            }
            "worker.presence"
                if event
                    .payload
                    .get("online")
                    .and_then(serde_json::Value::as_bool)
                    == Some(false) =>
            {
                let Some(worker_id) = event
                    .payload
                    .get("workerId")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|raw| WorkerId::new(raw).ok())
                else {
                    resume.resolve();
                    continue;
                };
                let end = resume::check_end(deadline);
                match resume::worker_events(client, &[worker_id], &[], end).await? {
                    Check::Unresolved => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    Check::Resolved(events) => {
                        resume.resolve();
                        if !events.is_empty() {
                            state.pending_workers.extend(events);
                        }
                        continue;
                    }
                }
            }
            "worker.paired"
                if event
                    .payload
                    .get("approval")
                    .and_then(serde_json::Value::as_str)
                    == Some("pending") =>
            {
                let Some(worker_id) = event
                    .payload
                    .get("workerId")
                    .and_then(serde_json::Value::as_str)
                    .and_then(|raw| WorkerId::new(raw).ok())
                else {
                    resume.resolve();
                    continue;
                };
                let end = resume::check_end(deadline);
                match resume::worker_events(client, &[], &[worker_id], end).await? {
                    Check::Unresolved => {
                        return Ok(finalize_pending_attention(state, resume, chats));
                    }
                    Check::Resolved(events) => {
                        resume.resolve();
                        if !events.is_empty() {
                            state.pending_workers.extend(events);
                        }
                        continue;
                    }
                }
            }
            _ => {
                resume.resolve();
                continue;
            }
        }
    }
}

/// Re-reads `failed` fleet candidates and matches only an authoritative terminal stamp
/// observed after the wait's Hub watermark.
///
/// A Task summary's `updatedAtMs` can change after termination (for example a later
/// ownership change), so a historical `failed` Task must not wake merely because its
/// summary was touched. Confirmed historical failures are cached for the wait, and
/// unverified candidates are retained across cycles with fair rotation so a large page of
/// candidates plus slow detail reads cannot permanently starve the last one.
#[derive(Default)]
struct FailedWatch {
    historical: HashSet<TaskId>,
    pending: Vec<TaskId>,
}

enum FailedCheck {
    New(WatchTerminal),
    Historical,
    Pending,
}

impl FailedWatch {
    async fn observe(
        &mut self,
        client: &Client,
        tasks: &[SnapshotTaskSummary],
        watermark: i64,
        deadline: Option<Instant>,
    ) -> Result<Vec<WatchTerminal>, CliError> {
        for task in tasks {
            if matches!(task.state, TaskState::Execution(TaskStatus::Failed))
                && !self.historical.contains(&task.id)
                && !self.pending.contains(&task.id)
            {
                self.pending.push(task.id.clone());
            }
        }
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        let ordered = std::mem::take(&mut self.pending);
        let cycle_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(cycle_end, |deadline| deadline.min(cycle_end));
        let mut results = stream::iter(ordered.into_iter().enumerate().map(
            |(index, task_id)| async move {
                let outcome = verify_failed(client, &task_id, watermark, end).await;
                (index, task_id, outcome)
            },
        ))
        .buffer_unordered(TARGET_READ_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        results.sort_by_key(|(index, _, _)| *index);
        let mut matched = Vec::new();
        let mut next_pending = Vec::new();
        for (_, task_id, outcome) in results {
            match outcome? {
                FailedCheck::New(terminal) => matched.push(terminal),
                FailedCheck::Historical => {
                    self.historical.insert(task_id);
                }
                FailedCheck::Pending => next_pending.push(task_id),
            }
        }
        if !next_pending.is_empty() {
            let step = TARGET_READ_CONCURRENCY.min(next_pending.len()) % next_pending.len();
            next_pending.rotate_left(step);
        }
        self.pending = next_pending;
        Ok(matched)
    }
}

async fn verify_failed(
    client: &Client,
    task_id: &TaskId,
    watermark: i64,
    end: Instant,
) -> Result<FailedCheck, CliError> {
    if Instant::now() >= end {
        return Ok(FailedCheck::Pending);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.state, TaskState::Execution(TaskStatus::Failed)) =>
        {
            match task.terminal_at_ms {
                Some(terminal_at_ms) if terminal_at_ms >= watermark => Ok(FailedCheck::New(
                    WatchTerminal::task(task.id.to_string(), task.state),
                )),
                Some(_) => Ok(FailedCheck::Historical),
                None => Ok(FailedCheck::Pending),
            }
        }
        Ok(Ok(_)) => Ok(FailedCheck::Pending),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(FailedCheck::Pending),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(FailedCheck::Pending),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{InboxDecision, TaskId, WorkerId};

    fn inbox(
        read_at_ms: Option<i64>,
        decision: Option<InboxDecision>,
        withdrawn_at_ms: Option<i64>,
    ) -> InboxMessage {
        InboxMessage {
            id: "msg_00000000000000000000000000000001".to_owned(),
            sender_worker_id: WorkerId::new("0000000000000000").unwrap(),
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            markdown: "note".to_owned(),
            created_at_ms: 100,
            read_at_ms,
            decision,
            answer: None,
            withdrawn_at_ms,
        }
    }

    #[test]
    fn attention_requires_unread_or_pending_decision() {
        assert!(is_inbox_attention(&inbox(None, None, None)));
        assert!(!is_inbox_attention(&inbox(Some(200), None, None)));
        assert!(is_inbox_attention(&inbox(
            Some(200),
            Some(InboxDecision::default()),
            None
        )));
        assert!(!is_inbox_attention(&inbox(
            Some(200),
            Some(InboxDecision::default()),
            Some(300)
        )));
    }
}
