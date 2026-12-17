//! Fleet waits: visible-fleet idle/round conditions and the combined fleet/Inbox wake.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::{Client, ClientError};
use protocol::{
    InboxCursor, SnapshotTaskSummary, TaskArchiveFilter, TaskId, TaskListQuery, TaskReadResponse,
    TaskState,
};

use super::inbox_wait::InboxWatch;
use super::{
    finish_wait, is_not_found, pause, runtime, Backoff, Target, TARGET_POLL_INTERVAL,
    TARGET_READ_CONCURRENCY,
};
use crate::output::{WatchDecision, WatchInboxMessage, WatchTerminal};
use crate::CliError;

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
    let mut backoff = Backoff::new();
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    let mut settled_armed = false;
    loop {
        let poll_started = Instant::now();
        let poll_end = deadline.map_or(poll_started + TARGET_POLL_INTERVAL, |deadline| {
            deadline.min(poll_started + TARGET_POLL_INTERVAL)
        });
        let tasks = match tokio::time::timeout_at(poll_end, list_visible_tasks(client)).await {
            Ok(Ok(tasks)) => tasks,
            Ok(Err(error)) if error.is_retryable() => {
                pause(deadline, backoff.take()).await?;
                continue;
            }
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                let delay = backoff.take();
                pause(deadline, delay).await?;
                continue;
            }
        };
        backoff.reset();
        let matched = match target {
            Target::Idle => observe_fleet_idle(client, &tasks, deadline).await?,
            Target::Round(number) => observe_fleet_round(client, &tasks, number, deadline).await?,
            Target::Settled => {
                if !settled_armed {
                    for task in &tasks {
                        settled_baseline
                            .entry(task.id.to_string())
                            .or_insert(task.rounds.settled);
                    }
                    settled_armed = true;
                    Vec::new()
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
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    let mut settled_armed = false;
    let mut inbox = InboxWatch::new(after);
    loop {
        let poll_started = Instant::now();
        let poll_end = deadline.map_or(poll_started + TARGET_POLL_INTERVAL, |deadline| {
            deadline.min(poll_started + TARGET_POLL_INTERVAL)
        });
        let (tasks_result, inbox_result) = match tokio::time::timeout_at(poll_end, async {
            tokio::join!(list_visible_tasks(client), inbox.poll(client))
        })
        .await
        {
            Ok(results) => results,
            Err(_) => {
                if pause(deadline, backoff.take()).await.is_err() {
                    return Ok(inbox.timeout_decision());
                }
                continue;
            }
        };
        let tasks = match tasks_result {
            Ok(tasks) => Some(tasks),
            Err(error) if error.is_retryable() => None,
            Err(error) => return Err(runtime(error)),
        };
        let inbox_poll = match inbox_result {
            Ok(poll) => Some(poll),
            Err(error) if error.is_retryable() => None,
            Err(error) => return Err(runtime(error)),
        };
        if tasks.is_none() && inbox_poll.is_none() {
            if pause(deadline, backoff.take()).await.is_err() {
                return Ok(inbox.timeout_decision());
            }
            continue;
        }
        backoff.reset();

        let mut matched_rounds = Vec::new();
        if let Some(tasks) = tasks {
            if !settled_armed {
                for task in &tasks {
                    settled_baseline
                        .entry(task.id.to_string())
                        .or_insert(task.rounds.settled);
                }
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
        let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
        if pause(deadline, delay).await.is_err() {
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

/// Read every visible non-archived Task summary; pagination is bounded by the caller.
async fn list_visible_tasks(client: &Client) -> Result<Vec<SnapshotTaskSummary>, ClientError> {
    let mut tasks = Vec::new();
    let mut cursor = None;
    loop {
        let page = client
            .list_tasks(&TaskListQuery {
                archived: TaskArchiveFilter::Exclude,
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await?;
        tasks.extend(page.tasks);
        match page.next_cursor {
            None => break,
            Some(next) if cursor.as_deref() == Some(next.as_str()) => break,
            Some(next) => cursor = Some(next),
        }
    }
    Ok(tasks)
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
