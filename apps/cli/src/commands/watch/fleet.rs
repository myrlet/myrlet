//! Fleet waits: visible-fleet idle/round conditions and the combined fleet/Inbox wake.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{
    InboxCursor, SnapshotTaskSummary, TaskArchiveFilter, TaskId, TaskListQuery, TaskReadResponse,
    TaskState,
};

use super::inbox_wait::{InboxStep, InboxWatch};
use super::{
    finish_wait, is_not_found, pause, runtime, Backoff, Target, TARGET_POLL_INTERVAL,
    TARGET_READ_CONCURRENCY,
};
use crate::output::{WatchDecision, WatchInboxMessage, WatchTerminal};
use crate::CliError;

/// One bounded page read while walking the visible fleet.
enum TaskStep {
    Progress,
    Ready(Vec<SnapshotTaskSummary>),
    Retry,
}

/// Preserves pagination progress across retries and transient read failures.
#[derive(Default)]
struct TaskScan {
    tasks: Vec<SnapshotTaskSummary>,
    next_cursor: Option<String>,
}

impl TaskScan {
    fn new() -> Self {
        Self::default()
    }

    async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<TaskStep, CliError> {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        let query = TaskListQuery {
            archived: TaskArchiveFilter::Exclude,
            cursor: self.next_cursor.clone(),
            ..Default::default()
        };
        let read = tokio::time::timeout_at(end, client.list_tasks(&query)).await;
        let page = match read {
            Ok(Ok(page)) => page,
            Ok(Err(error)) if error.is_retryable() => return Ok(TaskStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(CliError::Timeout);
                }
                return Ok(TaskStep::Retry);
            }
        };
        self.tasks.extend(page.tasks);
        let repeated_cursor = match (&self.next_cursor, &page.next_cursor) {
            (Some(current), Some(next)) => current == next,
            _ => false,
        };
        match page.next_cursor {
            Some(next) if !repeated_cursor => {
                self.next_cursor = Some(next);
                Ok(TaskStep::Progress)
            }
            _ => {
                self.next_cursor = None;
                Ok(TaskStep::Ready(std::mem::take(&mut self.tasks)))
            }
        }
    }
}

async fn hub_watermark(client: &Client, deadline: Option<Instant>) -> Result<i64, CliError> {
    let mut backoff = Backoff::new();
    loop {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        match tokio::time::timeout_at(end, client.stats()).await {
            Ok(Ok(stats)) => return Ok(stats.generated_at_ms),
            Ok(Err(error)) if error.is_retryable() => {
                if pause(deadline, backoff.take()).await.is_err() {
                    return Err(CliError::Timeout);
                }
            }
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(CliError::Timeout);
                }
                if pause(deadline, backoff.take()).await.is_err() {
                    return Err(CliError::Timeout);
                }
            }
        }
    }
}

/// Arm the settled-round baseline against the wait's Hub-time watermark.
///
/// A Task on a later fleet page can settle between wait start and its first page read.
/// Its summary then already carries the incremented count; if its updated stamp is at or
/// after the watermark, confirm the latest settled Round's end time before deciding whether
/// that settlement happened after the wait began.
async fn arm_settled_baseline(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    watermark: i64,
    baseline: &mut HashMap<String, u32>,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let mut matched = Vec::new();
    for task in tasks {
        let id = task.id.to_string();
        let settled = task.rounds.settled;
        baseline.insert(id.clone(), settled);
        if settled == 0 || task.updated_at_ms < watermark {
            continue;
        }
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        match tokio::time::timeout_at(end, client.round(&task.id, settled)).await {
            Ok(Ok(detail))
                if detail
                    .summary
                    .ended_at_ms
                    .is_some_and(|ended_at_ms| ended_at_ms >= watermark) =>
            {
                matched.push(WatchTerminal::round(id, settled));
            }
            Ok(Ok(_)) => {}
            Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => {
                // Leave it unbaselined so the next scan re-checks instead of missing it.
                baseline.remove(&id);
            }
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(CliError::Timeout);
                }
                baseline.remove(&id);
            }
        }
    }
    Ok(matched)
}

/// Fleet wait: block until any visible non-archived Task reaches the condition.
pub(super) async fn watch_fleet<W: Write>(
    client: &Client,
    target: Target,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let result = wait_fleet(client, target, deadline).await;
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_fleet(
    client: &Client,
    target: Target,
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let watermark = if matches!(target, Target::Settled) {
        Some(hub_watermark(client, deadline).await?)
    } else {
        None
    };
    let mut backoff = Backoff::new();
    let mut scan = TaskScan::new();
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    let mut settled_armed = false;
    loop {
        let poll_started = Instant::now();
        let tasks = loop {
            match scan.next_step(client, deadline).await? {
                TaskStep::Progress => {
                    backoff.reset();
                }
                TaskStep::Ready(tasks) => break tasks,
                TaskStep::Retry => {
                    if pause(deadline, backoff.take()).await.is_err() {
                        return Err(CliError::Timeout);
                    }
                }
            }
        };
        backoff.reset();
        let matched = match target {
            Target::Idle => observe_fleet_idle(client, &tasks, deadline).await?,
            Target::Round(number) => observe_fleet_round(client, &tasks, number, deadline).await?,
            Target::Settled => {
                let watermark = watermark.expect("settled wait has a watermark");
                if !settled_armed {
                    let armed = arm_settled_baseline(
                        client,
                        &tasks,
                        watermark,
                        &mut settled_baseline,
                        deadline,
                    )
                    .await?;
                    settled_armed = true;
                    armed
                } else {
                    let candidates = settled_candidates(&tasks, &mut settled_baseline);
                    observe_fleet_settled(client, candidates, &settled_baseline, deadline).await?
                }
            }
            _ => unreachable!("fleet wait requires idle, settled, or round"),
        };
        if !matched.is_empty() {
            return Ok(WatchDecision::matched(matched, Vec::new()));
        }
        let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
        pause(deadline, delay).await?;
    }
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
        let inbox_timed_out = matches!(&inbox_step, Err(CliError::Timeout));
        let mut made_progress = false;
        let mut any_ready = false;
        let task_tasks = match task_step {
            Some(step) => match step {
                Ok(TaskStep::Progress) => {
                    made_progress = true;
                    next_task_poll = Instant::now();
                    None
                }
                Ok(TaskStep::Ready(tasks)) => {
                    any_ready = true;
                    next_task_poll = Instant::now() + TARGET_POLL_INTERVAL;
                    Some(tasks)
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
            Ok(InboxStep::Retry) | Err(CliError::Timeout) => None,
            Err(error) => return Err(error),
        };

        let mut matched_rounds = Vec::new();
        if let Some(tasks) = task_tasks {
            if !settled_armed {
                matched_rounds = match arm_settled_baseline(
                    client,
                    &tasks,
                    watermark,
                    &mut settled_baseline,
                    deadline,
                )
                .await
                {
                    Ok(matched) => matched,
                    Err(CliError::Timeout) => return Ok(inbox.timeout_decision()),
                    Err(error) => return Err(error),
                };
                settled_armed = true;
            } else {
                let candidates = settled_candidates(&tasks, &mut settled_baseline);
                matched_rounds =
                    observe_fleet_settled(client, candidates, &settled_baseline, deadline).await?;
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
        if task_timed_out || inbox_timed_out {
            return Ok(inbox.timeout_decision());
        }
        if made_progress {
            backoff.reset();
            continue;
        }
        if any_ready {
            backoff.reset();
            let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
            if pause(deadline, delay).await.is_err() {
                return Ok(inbox.timeout_decision());
            }
            continue;
        }
        if pause(deadline, backoff.take()).await.is_err() {
            return Ok(inbox.timeout_decision());
        }
    }
}

fn settled_candidates(
    tasks: &[SnapshotTaskSummary],
    baseline: &mut HashMap<String, u32>,
) -> Vec<String> {
    let mut candidates = Vec::new();
    for task in tasks {
        let id = task.id.to_string();
        let settled = baseline.get(&id).copied();
        match settled {
            Some(baseline) if task.rounds.settled > baseline => candidates.push(id),
            Some(_) => {}
            None if task.rounds.settled > 0 => candidates.push(id),
            None => {
                baseline.insert(id, 0);
            }
        }
    }
    candidates
}

fn idle_candidates(tasks: &[SnapshotTaskSummary]) -> Vec<String> {
    tasks
        .iter()
        .filter(|task| {
            matches!(task.state, TaskState::Execution(protocol::TaskStatus::Idle))
                && task.control_available
        })
        .map(|task| task.id.to_string())
        .collect()
}

async fn observe_fleet_idle(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let candidates = idle_candidates(tasks);
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let mut results = stream::iter(
        candidates
            .into_iter()
            .enumerate()
            .map(|(index, id)| async move { (index, verify_idle(client, &id, deadline).await) }),
    )
    .buffer_unordered(TARGET_READ_CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    results.sort_by_key(|(index, _)| *index);
    let mut matched = Vec::new();
    for (_, result) in results {
        if let Some(entry) = result? {
            matched.push(entry);
        }
    }
    Ok(matched)
}

async fn verify_idle(
    client: &Client,
    id: &str,
    deadline: Option<Instant>,
) -> Result<Option<WatchTerminal>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    match tokio::time::timeout_at(end, client.get_task(&TaskId::new(id))).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.state, TaskState::Execution(protocol::TaskStatus::Idle))
                && task.control_available =>
        {
            Ok(Some(WatchTerminal::task(task.id.to_string(), task.state)))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

async fn observe_fleet_round(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    number: u32,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let candidates: Vec<String> = tasks
        .iter()
        .filter(|task| task.rounds.settled >= number)
        .map(|task| task.id.to_string())
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let mut results = stream::iter(candidates.into_iter().enumerate().map(
        |(index, id)| async move { (index, verify_round(client, &id, number, deadline).await) },
    ))
    .buffer_unordered(TARGET_READ_CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    results.sort_by_key(|(index, _)| *index);
    let mut matched = Vec::new();
    for (_, result) in results {
        if let Some(entry) = result? {
            matched.push(entry);
        }
    }
    Ok(matched)
}

async fn verify_round(
    client: &Client,
    id: &str,
    number: u32,
    deadline: Option<Instant>,
) -> Result<Option<WatchTerminal>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    let read = tokio::time::timeout_at(end, client.round(&TaskId::new(id), number)).await;
    match read {
        Ok(Ok(detail)) if detail.summary.ended_at_ms.is_some() => {
            Ok(Some(WatchTerminal::round(id.to_string(), number)))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

async fn observe_fleet_settled(
    client: &Client,
    candidates: Vec<String>,
    baseline: &HashMap<String, u32>,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let baselines: HashMap<String, u32> = baseline.clone();
    let mut results = stream::iter(candidates.into_iter().enumerate().map(|(index, id)| {
        let baseline = baselines.get(&id).copied().unwrap_or(0);
        async move { (index, verify_settled(client, &id, baseline, deadline).await) }
    }))
    .buffer_unordered(TARGET_READ_CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    results.sort_by_key(|(index, _)| *index);
    let mut matched = Vec::new();
    for (_, result) in results {
        if let Some(entry) = result? {
            matched.push(entry);
        }
    }
    Ok(matched)
}

async fn verify_settled(
    client: &Client,
    id: &str,
    baseline: u32,
    deadline: Option<Instant>,
) -> Result<Option<WatchTerminal>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    match tokio::time::timeout_at(end, client.get_task(&TaskId::new(id))).await {
        Ok(Ok(TaskReadResponse::Full { task, .. })) if task.rounds.settled > baseline => Ok(Some(
            WatchTerminal::round(task.id.to_string(), task.rounds.settled),
        )),
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}
