//! Fleet waits: visible-fleet idle/round conditions and the combined fleet/Inbox wake.

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{SnapshotTaskSummary, TaskId, TaskReadResponse, TaskState};

use super::fleet_scan::{hub_watermark, TaskScan, TaskStep};
use super::resume::{self, Check, ResumeDriver, ResumeInterest};
use super::{
    finish_wait, is_not_found, pause, runtime, Backoff, EventCursor, Target, TARGET_POLL_INTERVAL,
    TARGET_READ_CONCURRENCY,
};
use crate::output::{WatchDecision, WatchTerminal};
use crate::CliError;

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
                .settled_received_at_ms
                .is_some_and(|received_at_ms| received_at_ms >= watermark)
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
/// Its summary then already carries the incremented count; if its Hub settlement receipt is
/// at or after the watermark, confirm the latest settled Round's Hub receipt before deciding
/// whether that settlement happened after the wait began. Unverified counts stay baselined
/// and are tracked in `pending` for a later exact Round check instead of being forgotten.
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
        if settled == 0
            || !task
                .rounds
                .settled_received_at_ms
                .is_some_and(|received_at_ms| received_at_ms >= watermark)
        {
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
pub(super) async fn watch_fleet<W: Write, E: Write>(
    client: &Client,
    target: Target,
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
        ResumeInterest::Settled,
    );
    let result = match wait_fleet(client, target, deadline, &mut resume, stderr).await {
        Ok(decision) => Ok(decision),
        Err(CliError::Timeout) => Ok(WatchDecision::timeout(Vec::new())),
        Err(error) => Err(error),
    };
    super::emit_resume_diagnostic(&mut resume, stderr);
    let result = result.map(|decision| resume.decorate(decision));
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_fleet<W: Write>(
    client: &Client,
    target: Target,
    deadline: Option<Instant>,
    resume: &mut ResumeDriver,
    stderr: &mut W,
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
        super::emit_resume_diagnostic(resume, stderr);
        let poll_started = Instant::now();
        match resume_settled_step(client, resume, deadline).await? {
            SettledResume::Matched(decision) => return Ok(*decision),
            SettledResume::Pending => pause(deadline, backoff.take()).await?,
            SettledResume::Idle => {}
        }
        let matched = loop {
            match resume_settled_step(client, resume, deadline).await? {
                SettledResume::Matched(decision) => return Ok(*decision),
                SettledResume::Pending => {
                    pause(deadline, backoff.take()).await?;
                }
                SettledResume::Idle => {}
            }
            match scan.next_step(client, deadline).await? {
                TaskStep::Retry => {
                    if resume::pause_or_event(resume, deadline, backoff.take())
                        .await
                        .is_err()
                    {
                        return Err(CliError::Timeout);
                    }
                }
                TaskStep::Page(page) => {
                    let page_matches = match target {
                        Target::Idle => observe_fleet_idle(client, &page.tasks, deadline).await?,
                        Target::Round(number) => {
                            observe_fleet_round(client, &page.tasks, number, deadline).await?
                        }
                        Target::Settled => {
                            let watermark = watermark.expect("settled wait has a watermark");
                            if !settled_armed {
                                arm_settled_baseline(
                                    client,
                                    &page.tasks,
                                    watermark,
                                    &mut settled_baseline,
                                    &mut pending_baseline,
                                    deadline,
                                )
                                .await?
                            } else {
                                let mut matches = verify_pending_baseline(
                                    client,
                                    &page.tasks,
                                    watermark,
                                    &mut pending_baseline,
                                    deadline,
                                )
                                .await?;
                                let candidates =
                                    settled_candidates(&page.tasks, &mut settled_baseline);
                                matches.extend(
                                    observe_fleet_settled(
                                        client,
                                        candidates,
                                        &settled_baseline,
                                        deadline,
                                    )
                                    .await?,
                                );
                                matches
                            }
                        }
                        _ => unreachable!("fleet wait requires idle, settled, or round"),
                    };
                    backoff.reset();
                    if !page_matches.is_empty() {
                        break page_matches;
                    }
                    if page.complete {
                        if matches!(target, Target::Settled) {
                            settled_armed = true;
                        }
                        break Vec::new();
                    }
                }
            }
        };
        if !matched.is_empty() {
            return Ok(WatchDecision::matched(matched, Vec::new()));
        }
        let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
        resume::pause_or_event(resume, deadline, delay).await?;
    }
}

enum SettledResume {
    Idle,
    Pending,
    Matched(Box<WatchDecision>),
}

/// Confirm replayed settlement hints through authoritative Task reads, coalescing consecutive
/// confirmed settlements and deduplicating by `(Task, Round)`.
async fn resume_settled_step(
    client: &Client,
    resume: &mut ResumeDriver,
    deadline: Option<Instant>,
) -> Result<SettledResume, CliError> {
    let mut matched = Vec::new();
    loop {
        let Some(event) = resume.front_event() else {
            return Ok(if matched.is_empty() {
                SettledResume::Idle
            } else {
                SettledResume::Matched(Box::new(WatchDecision::matched(matched, Vec::new())))
            });
        };
        if !resume::is_settlement(&event) {
            if !matched.is_empty() {
                break;
            }
            resume.resolve();
            continue;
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
            Check::Unresolved => {
                if matched.is_empty() {
                    return Ok(SettledResume::Pending);
                }
                break;
            }
            Check::Resolved(None) => {
                resume.resolve();
                continue;
            }
            Check::Resolved(Some(terminal)) => {
                resume.resolve();
                resume::push_unique_round(&mut matched, terminal);
            }
        }
    }
    Ok(SettledResume::Matched(Box::new(WatchDecision::matched(
        matched,
        Vec::new(),
    ))))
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
    let task_id = crate::commands::parse_task_id(id)?;
    match tokio::time::timeout_at(end, client.get_task(&task_id)).await {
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
    let task_id = crate::commands::parse_task_id(id)?;
    let read = tokio::time::timeout_at(end, client.round(&task_id, number)).await;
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
    let task_id = crate::commands::parse_task_id(id)?;
    match tokio::time::timeout_at(end, client.get_task(&task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if task.archived_at_ms.is_none() && task.rounds.settled > baseline =>
        {
            Ok(Some(WatchTerminal::round(
                task.id.to_string(),
                task.rounds.settled,
            )))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}
