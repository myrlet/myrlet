//! Combined fleet/Inbox wake orchestration behind `watch --until any`.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use tokio::time::Instant;

use client::Client;
use protocol::InboxCursor;

use super::fleet::{
    arm_settled_baseline, observe_fleet_settled, settled_candidates, verify_pending_baseline,
};
use super::fleet_scan::{hub_watermark, TaskScan, TaskStep};
use super::inbox_wait::{InboxStep, InboxWatch};
use super::{finish_wait, pause, Backoff, TARGET_POLL_INTERVAL};
use crate::output::{WatchDecision, WatchInboxMessage};
use crate::CliError;

fn deadline_any_decision(inbox: &mut InboxWatch) -> WatchDecision {
    let poll = inbox.take_deadline_poll();
    if poll.messages.is_empty() {
        return inbox.timeout_decision();
    }
    let cursor = inbox.cursor_string();
    let messages = poll
        .messages
        .into_iter()
        .map(WatchInboxMessage::from)
        .collect();
    WatchDecision::matched_any(Vec::new(), messages, cursor)
}

/// Combined wait: wake on a new fleet Round settlement or a new Inbox message.
pub(super) async fn watch_any<W: Write>(
    client: &Client,
    after: Option<InboxCursor>,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let result = wait_any(client, after, deadline).await;
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_any(
    client: &Client,
    after: Option<InboxCursor>,
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    let mut task_scan = TaskScan::new();
    let mut inbox = InboxWatch::new(after);
    let watermark = match hub_watermark(client, deadline).await {
        Ok(watermark) => watermark,
        Err(CliError::Timeout) => return Ok(inbox.timeout_decision()),
        Err(error) => return Err(error),
    };
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    let mut pending_baseline: HashMap<String, u32> = HashMap::new();
    let mut settled_armed = false;
    let mut next_task_poll = Instant::now();
    loop {
        let poll_started = Instant::now();
        let poll_tasks = Instant::now() >= next_task_poll;
        let (task_step, inbox_step) = if poll_tasks {
            let (task_step, inbox_step) = tokio::join!(
                task_scan.next_step(client, deadline),
                inbox.next_step(client, deadline)
            );
            (Some(task_step), inbox_step)
        } else {
            (None, inbox.next_step(client, deadline).await)
        };
        let task_timed_out = task_step
            .as_ref()
            .is_some_and(|result| matches!(result, Err(CliError::Timeout)));
        let mut inbox_timed_out = matches!(&inbox_step, Err(CliError::Timeout));
        let mut made_progress = false;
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
        let (matched_messages, cursor) = match inbox_poll {
            Some(poll) => {
                let matched_cursor = poll.cursor.map(|cursor| cursor.encode());
                let messages = poll
                    .messages
                    .into_iter()
                    .map(WatchInboxMessage::from)
                    .collect();
                (messages, matched_cursor.or_else(|| inbox.cursor_string()))
            }
            None => (Vec::new(), inbox.cursor_string()),
        };
        if !matched_rounds.is_empty() || !matched_messages.is_empty() {
            return Ok(WatchDecision::matched_any(
                matched_rounds,
                matched_messages,
                cursor,
            ));
        }
        if baseline_timed_out || task_timed_out || inbox_timed_out {
            return Ok(deadline_any_decision(&mut inbox));
        }
        if made_progress {
            backoff.reset();
            continue;
        }
        if any_ready {
            backoff.reset();
            let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
            if pause(deadline, delay).await.is_err() {
                return Ok(deadline_any_decision(&mut inbox));
            }
            continue;
        }
        if pause(deadline, backoff.take()).await.is_err() {
            return Ok(deadline_any_decision(&mut inbox));
        }
    }
}
