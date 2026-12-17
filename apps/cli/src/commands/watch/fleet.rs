//! Fleet waits: visible-fleet idle/round conditions and the combined fleet/Inbox wake.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{
    SnapshotTaskSummary, TaskArchiveFilter, TaskId, TaskListQuery, TaskReadResponse, TaskState,
};

use super::{
    finish_wait, is_not_found, pause, runtime, Backoff, Target, TARGET_POLL_INTERVAL,
    TARGET_READ_CONCURRENCY,
};
use crate::output::{WatchDecision, WatchTerminal};
use crate::CliError;

/// One bounded page read while walking the visible fleet.
pub(super) enum TaskStep {
    Progress,
    Ready(Vec<SnapshotTaskSummary>),
    Retry,
}

/// Preserves pagination progress across retries and transient read failures.
#[derive(Default)]
pub(super) struct TaskScan {
    tasks: Vec<SnapshotTaskSummary>,
    next_cursor: Option<String>,
}

impl TaskScan {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) async fn next_step(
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

pub(super) async fn hub_watermark(
    client: &Client,
    deadline: Option<Instant>,
) -> Result<i64, CliError> {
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

enum RoundCheck {
    NewSettlement,
    OldSettlement,
    Retry,
    TimedOut,
}

async fn check_round_after_watermark(
    client: &Client,
    task_id: &TaskId,
    number: u32,
    watermark: i64,
    deadline: Option<Instant>,
) -> Result<RoundCheck, CliError> {
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    match tokio::time::timeout_at(end, client.round(task_id, number)).await {
        Ok(Ok(detail)) => Ok(
            if detail
                .summary
                .ended_at_ms
                .is_some_and(|ended_at_ms| ended_at_ms >= watermark)
            {
                RoundCheck::NewSettlement
            } else {
                RoundCheck::OldSettlement
            },
        ),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(RoundCheck::Retry),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Ok(RoundCheck::TimedOut)
            } else {
                Ok(RoundCheck::Retry)
            }
        }
    }
}

/// Arm the settled-round baseline against the wait's Hub-time watermark.
///
/// A Task on a later fleet page can settle between wait start and its first page read.
/// Its summary then already carries the incremented count; if its updated stamp is at or
/// after the watermark, confirm the latest settled Round's end time before deciding whether
/// that settlement happened after the wait began. Unverified counts stay baselined and are
/// tracked in `pending` for a later exact Round check instead of being forgotten.
pub(super) async fn arm_settled_baseline(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    watermark: i64,
    baseline: &mut HashMap<String, u32>,
    pending: &mut HashMap<String, u32>,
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
        match check_round_after_watermark(client, &task.id, settled, watermark, deadline).await? {
            RoundCheck::NewSettlement => matched.push(WatchTerminal::round(id, settled)),
            RoundCheck::OldSettlement => {}
            RoundCheck::Retry => {
                pending.insert(id, settled);
            }
            RoundCheck::TimedOut => {
                if !matched.is_empty() {
                    return Ok(matched);
                }
                return Err(CliError::Timeout);
            }
        }
    }
    Ok(matched)
}

/// Re-check baselined Tasks whose watermark comparison failed transiently earlier.
pub(super) async fn verify_pending_baseline(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    watermark: i64,
    pending: &mut HashMap<String, u32>,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let mut matched = Vec::new();
    for task in tasks {
        let id = task.id.to_string();
        let Some(settled) = pending.get(&id).copied() else {
            continue;
        };
        if task.rounds.settled != settled {
            pending.remove(&id);
            continue;
        }
        match check_round_after_watermark(client, &task.id, settled, watermark, deadline).await? {
            RoundCheck::NewSettlement => {
                pending.remove(&id);
                matched.push(WatchTerminal::round(id, settled));
            }
            RoundCheck::OldSettlement => {
                pending.remove(&id);
            }
            RoundCheck::Retry => {}
            RoundCheck::TimedOut => {
                if !matched.is_empty() {
                    return Ok(matched);
                }
                return Err(CliError::Timeout);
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
    let mut pending_baseline: HashMap<String, u32> = HashMap::new();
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
                        &mut pending_baseline,
                        deadline,
                    )
                    .await?;
                    settled_armed = true;
                    armed
                } else {
                    let mut matches = verify_pending_baseline(
                        client,
                        &tasks,
                        watermark,
                        &mut pending_baseline,
                        deadline,
                    )
                    .await?;
                    let candidates = settled_candidates(&tasks, &mut settled_baseline);
                    matches.extend(
                        observe_fleet_settled(client, candidates, &settled_baseline, deadline)
                            .await?,
                    );
                    matches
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

pub(super) fn settled_candidates(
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

pub(super) async fn observe_fleet_settled(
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
